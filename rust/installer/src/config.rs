//! What the person chose: the disk, encryption, who they are, language,
//! keyboard, time zone, desktop, AI agents. JSON on stdin from the GUI (never a
//! file: it holds passwords), or a file for a scripted install.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Config {
    /// the whole disk to erase and install to, e.g. /dev/nvme0n1
    pub disk: String,
    /// must repeat `disk`: nothing is erased on one value alone
    pub erase_confirm: String,
    #[serde(default = "ext4")]
    pub filesystem: String, // ext4 | btrfs
    /// LUKS2 passphrase; none = not encrypted
    #[serde(default)]
    pub encrypt_passphrase: Option<String>,
    pub hostname: String,
    pub user: User,
    /// none = root stays locked (sudo for wheel)
    #[serde(default)]
    pub root_password: Option<String>,
    #[serde(default = "en_us")]
    pub locale: String,
    /// console keymap (vconsole), e.g. us, bg_bds-utf8, jp106
    #[serde(default = "us")]
    pub keymap: String,
    /// XKB layouts for the desktops (X11 + Wayland compositors that read it)
    #[serde(default = "us")]
    pub xkb_layout: String,
    #[serde(default)]
    pub xkb_variant: String,
    #[serde(default = "utc")]
    pub timezone: String,
    /// none = the disc's own desktop
    #[serde(default)]
    pub desktop: Option<String>,
    /// the AI agents to install on the first online boot; empty = the defaults
    #[serde(default)]
    pub agents: Vec<String>,
    /// standing instructions for the agents, base64 (the installer page's)
    #[serde(default)]
    pub prompt_b64: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct User {
    pub name: String,
    #[serde(default)]
    pub full_name: String,
    pub password: String,
}

fn ext4() -> String {
    "ext4".into()
}
fn en_us() -> String {
    "en_US.UTF-8".into()
}
fn us() -> String {
    "us".into()
}
fn utc() -> String {
    "UTC".into()
}

fn word(s: &str, max: usize, extra: &str) -> bool {
    !s.is_empty() && s.len() <= max && s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

impl Config {
    /// Every value is checked before anything is touched — and everything
    /// that ends up in a file or a command line is plain by construction.
    pub fn validate(&self) -> Result<(), String> {
        if !self.disk.starts_with("/dev/") || !word(&self.disk[5..], 64, "/-_.") {
            return Err(format!("disk: '{}' isn't a /dev path", self.disk));
        }
        if self.erase_confirm != self.disk {
            return Err("erase_confirm must name the same disk: nothing is erased on one value alone".into());
        }
        if !matches!(self.filesystem.as_str(), "ext4" | "btrfs") {
            return Err(format!("filesystem: '{}' (ext4 or btrfs)", self.filesystem));
        }
        if let Some(p) = &self.encrypt_passphrase
            && (p.len() < 8 || p.contains('\n'))
        {
            return Err("encryption passphrase: at least 8 characters, one line".into());
        }
        // RFC 1123 host name label
        if !word(&self.hostname, 63, "-") || self.hostname.starts_with('-') || self.hostname.ends_with('-') {
            return Err(format!("hostname: '{}' (letters, digits, '-'; up to 63)", self.hostname));
        }
        let n = &self.user.name;
        if !(n.len() <= 32
            && n.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c == '_')
            && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-'))
            || ["root", "veloguard"].contains(&n.as_str())
        {
            return Err(format!("user name: '{n}' (lowercase, digits, _ -; not root)"));
        }
        if self.user.full_name.contains([':', '\n', ',']) {
            return Err("full name: no ':' ',' or line breaks".into());
        }
        if self.user.password.len() < 4 || self.user.password.contains(['\n', ':']) {
            return Err("password: at least 4 characters, no ':' or line breaks".into());
        }
        if let Some(r) = &self.root_password
            && (r.len() < 4 || r.contains(['\n', ':']))
        {
            return Err("root password: at least 4 characters, no ':' or line breaks".into());
        }
        if !matches!(self.locale.as_str(), "en_US.UTF-8" | "bg_BG.UTF-8" | "ja_JP.UTF-8") {
            return Err(format!("locale: '{}' (en_US.UTF-8, bg_BG.UTF-8, ja_JP.UTF-8)", self.locale));
        }
        if !word(&self.keymap, 40, "-_.") {
            return Err(format!("keymap: '{}'", self.keymap));
        }
        if !word(&self.xkb_layout, 64, ",_-") || !(self.xkb_variant.is_empty() || word(&self.xkb_variant, 64, ",_-")) {
            return Err("keyboard layout/variant: letters, digits, ',', '_' and '-' only".into());
        }
        if !word(&self.timezone, 64, "/_-+") || self.timezone.contains("..") {
            return Err(format!("timezone: '{}'", self.timezone));
        }
        if let Some(d) = &self.desktop
            && !matches!(d.as_str(), "hyprland" | "gnome" | "xfce" | "niri" | "i3" | "cosmic" | "cleanconfig" | "headless")
        {
            return Err(format!("desktop: '{d}'"));
        }
        for a in &self.agents {
            if !matches!(a.as_str(), "claude-code" | "codex" | "kimi" | "hermes" | "openclaw" | "none") {
                return Err(format!("agent: '{a}'"));
            }
        }
        if let Some(p) = &self.prompt_b64
            && !(p == "none" || (p.len() <= 32768 && p.chars().all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c))))
        {
            return Err("prompt_b64: base64 only".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok() -> Config {
        serde_json::from_str(
            r#"{"disk":"/dev/nvme0n1","erase_confirm":"/dev/nvme0n1","hostname":"veloguard-pc",
                "user":{"name":"ivelin","full_name":"Ivelin","password":"secret12"},
                "timezone":"Europe/Sofia","xkb_layout":"us,bg","xkb_variant":",phonetic"}"#,
        )
        .unwrap()
    }

    #[test]
    fn a_normal_config_passes_with_defaults() {
        let c = ok();
        c.validate().unwrap();
        assert_eq!((c.filesystem.as_str(), c.locale.as_str(), c.keymap.as_str()), ("ext4", "en_US.UTF-8", "us"));
        assert!(c.encrypt_passphrase.is_none() && c.root_password.is_none());
    }

    #[test]
    fn nothing_odd_gets_through() {
        let bad: Vec<Box<dyn Fn(&mut Config)>> = vec![
            Box::new(|c| c.erase_confirm = "/dev/sda".into()),
            Box::new(|c| c.disk = "/dev/sda; rm -rf /".into()),
            Box::new(|c| c.disk = "sda".into()),
            Box::new(|c| c.hostname = "-bad".into()),
            Box::new(|c| c.hostname = "has space".into()),
            Box::new(|c| c.user.name = "Root".into()),
            Box::new(|c| c.user.name = "root".into()),
            Box::new(|c| c.user.password = "a:b:c".into()),
            Box::new(|c| c.user.full_name = "x\ny".into()),
            Box::new(|c| c.timezone = "../../etc/shadow".into()),
            Box::new(|c| c.keymap = "us $(id)".into()),
            Box::new(|c| c.encrypt_passphrase = Some("short".into())),
            Box::new(|c| c.desktop = Some("kde".into())),
            Box::new(|c| c.agents = vec!["curl|sh".into()]),
            Box::new(|c| c.prompt_b64 = Some("not base64!".into())),
            Box::new(|c| c.filesystem = "ntfs".into()),
            Box::new(|c| c.locale = "C".into()),
        ];
        for (i, f) in bad.iter().enumerate() {
            let mut c = ok();
            f(&mut c);
            assert!(c.validate().is_err(), "case {i} passed");
        }
    }
}
