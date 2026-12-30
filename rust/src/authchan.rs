//! Authenticated AI→kernel channel (anti-prompt-injection).
//!
//! The AI plane only ever *proposes* a typed action; the guard (policy engine)
//! approves it; and ONLY then does the guard seal the action with a per-boot
//! HMAC. The kernel executor refuses to act on a sealed channel unless the seal
//! matches exactly this action.
//!
//! So a prompt-injected or otherwise compromised AI cannot forge a privileged
//! kernel operation that skipped the policy gate — the seal can only be made
//! by code holding the in-process key, which is the guard itself. The key is
//! random per process, lives only in its memory, and is never logged or
//! written to disk.

use crate::actions::Action;
use crate::pyjson;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

fn key() -> &'static [u8; 32] {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    KEY.get_or_init(|| {
        let mut k = [0u8; 32];
        let n = unsafe { libc::getrandom(k.as_mut_ptr() as *mut libc::c_void, k.len(), 0) };
        assert_eq!(n, k.len() as isize, "no randomness for the guard's seal"); // never a guessable key
        k
    })
}

pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let pad = |b: u8| k.map(|x| x ^ b);
    let inner = Sha256::new().chain_update(pad(0x36)).chain_update(msg).finalize();
    Sha256::new().chain_update(pad(0x5c)).chain_update(inner).finalize().into()
}

/// Guard-only: stamp a policy-approved action with the channel's HMAC.
pub fn seal(a: &Action) -> String {
    let text = pyjson::dumps(&json!({"type": a.kind.name(), "params": a.params}));
    hmac_sha256(key(), text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Executor side: is `token` this guard's seal for exactly `a`? (Constant time.)
pub fn verify(a: &Action, token: &str) -> bool {
    let want = seal(a);
    want.len() == token.len() && want.bytes().zip(token.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::ActionType;

    #[test]
    fn hmac_is_the_standard_one() {
        // RFC 4231, test case 2
        let hex: String = hmac_sha256(b"Jefe", b"what do ya want for nothing?").iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        let hex: String = hmac_sha256(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First").iter()
            .map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    }

    #[test]
    fn a_seal_is_for_one_action_only() {
        let a = Action::new(ActionType::BlockIp, json!({"ip": "203.0.113.1"}));
        let s = seal(&a);
        assert!(verify(&a, &s));
        assert!(!verify(&Action::new(ActionType::BlockIp, json!({"ip": "203.0.113.2"})), &s));
        assert!(!verify(&Action::new(ActionType::UnblockIp, json!({"ip": "203.0.113.1"})), &s));
        assert!(!verify(&a, "") && !verify(&a, &"0".repeat(64)));
    }
}
