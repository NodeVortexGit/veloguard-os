//! What a desktop's bar, menus and keys call.
use crate::Tool;

mod osd;

pub const TOOLS: &[Tool] = &[
    Tool { name: "veloguard-osd", links: &["/usr/local/bin/veloguard-osd"], what: "the media keys: volume, microphone, brightness", run: osd::main },
];
