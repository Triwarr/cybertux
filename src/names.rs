//! File names that aren't UTF-8.
//!
//! Nearly every server uses UTF-8, but older files can have names in another encoding.
//! Those are shown as Latin-1 and sent back exactly as they came.

use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Default)]
pub struct Names(Mutex<HashMap<String, Vec<u8>>>);

impl Names {
    pub fn decode(&self, raw: &[u8]) -> String {
        match std::str::from_utf8(raw) {
            Ok(s) => s.to_string(),
            Err(_) => {
                let s: String = raw.iter().map(|b| *b as char).collect();
                self.0.lock().unwrap().insert(s.clone(), raw.to_vec());
                s
            }
        }
    }

    /// A path, or a command with a path at the end.
    pub fn encode(&self, path: &str) -> Vec<u8> {
        let odd = self.0.lock().unwrap();
        if odd.is_empty() {
            return path.as_bytes().to_vec();
        }
        let part = |p: &str| odd.get(p).cloned().unwrap_or_else(|| p.as_bytes().to_vec());
        path.split('/').map(part).collect::<Vec<_>>().join(&b'/')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn come_back_as_they_were() {
        let n = Names::default();
        assert_eq!(n.decode("ünï".as_bytes()), "ünï");
        assert_eq!(n.encode("RETR /ünï"), "RETR /ünï".as_bytes());
        assert_eq!(n.decode(b"caf\xe9.txt"), "café.txt");
        assert_eq!(n.encode("RETR /dir/café.txt"), b"RETR /dir/caf\xe9.txt");
    }
}
