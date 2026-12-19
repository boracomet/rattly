//! Cryptography for sessions, tokens and passwords, written on `std` alone.
//!
//! SHA-256, HMAC-SHA256 and PBKDF2-HMAC-SHA256, base64 and hex, a
//! constant-time comparison and random bytes from `/dev/urandom`.
//!
//! This code has not been audited. It is tested against the published vectors
//! of each algorithm, but treat it as you would any young crypto code.

mod encoding;
mod sha256;

pub use encoding::{base64_decode, base64_encode, base64url_decode, base64url_encode, hex_encode};
pub use sha256::{hmac_sha256, pbkdf2_sha256, sha256, Hmac, Sha256};

use std::io::Read;

/// Compares two byte strings in time that depends only on their lengths, so
/// that a comparison of secrets leaks nothing about where they differ.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut difference = 0u8;
    for index in 0..a.len() {
        difference |= a[index] ^ b[index];
    }
    difference == 0
}

/// Reads `count` random bytes from the kernel's generator.
pub fn random_bytes(count: usize) -> std::io::Result<Vec<u8>> {
    let mut file = std::fs::File::open("/dev/urandom")?;
    let mut bytes = vec![0u8; count];
    file.read_exact(bytes.as_mut_slice())?;
    Ok(bytes)
}

/// A random token of `bytes` random bytes, in base64url. 32 bytes is plenty
/// for a session id or a CSRF token.
///
/// It panics if `/dev/urandom` can't be read, since nothing secure can be
/// done without randomness.
pub fn random_token(bytes: usize) -> String {
    match random_bytes(bytes) {
        Ok(random) => base64url_encode(random.as_slice()),
        Err(error) => panic!("rattle-web: cannot read /dev/urandom: {}", error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_in_constant_time() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn makes_random_tokens() {
        let a = random_token(32);
        let b = random_token(32);
        assert_eq!(a.len(), 43);
        assert_ne!(a, b);
        assert_eq!(random_bytes(7).unwrap().len(), 7);
    }
}
