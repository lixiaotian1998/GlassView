use std::fs::File;
use std::io::Read;
use std::path::Path;

use windows::Win32::Security::Cryptography::{
    BCryptCloseAlgorithmProvider, BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash,
    BCryptHashData, BCryptOpenAlgorithmProvider, BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE,
    BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS, BCRYPT_SHA256_ALGORITHM,
};

/// Computes lowercase hex SHA-256 of any byte slice using Windows native BCrypt (0 extra crates).
#[cfg(test)]
pub fn sha256_bytes(data: &[u8]) -> Result<String, String> {
    let mut reader = data;
    sha256_reader(&mut reader)
}

/// Streams a file in 64KB chunks and computes lowercase hex SHA-256 via Windows BCrypt.
pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("无法打开待校验文件: {e}"))?;
    sha256_reader(&mut file)
}

fn sha256_reader<R: Read>(reader: &mut R) -> Result<String, String> {
    unsafe {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        BCryptOpenAlgorithmProvider(
            &mut alg,
            BCRYPT_SHA256_ALGORITHM,
            None,
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
        .ok()
        .map_err(|e| format!("BCryptOpenAlgorithmProvider failed: {e}"))?;

        let mut hash = BCRYPT_HASH_HANDLE::default();
        let create_res = BCryptCreateHash(alg, &mut hash, None, None, 0);
        if let Err(e) = create_res.ok() {
            let _ = BCryptCloseAlgorithmProvider(alg, 0);
            return Err(format!("BCryptCreateHash failed: {e}"));
        }

        let mut chunk = [0u8; 64 * 1024];
        loop {
            let n = match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    let _ = BCryptDestroyHash(hash);
                    let _ = BCryptCloseAlgorithmProvider(alg, 0);
                    return Err(format!("读取校验流失败: {e}"));
                }
            };
            if let Err(e) = BCryptHashData(hash, &chunk[..n], 0).ok() {
                let _ = BCryptDestroyHash(hash);
                let _ = BCryptCloseAlgorithmProvider(alg, 0);
                return Err(format!("BCryptHashData failed: {e}"));
            }
        }

        let mut digest = [0u8; 32];
        let finish_res = BCryptFinishHash(hash, &mut digest, 0).ok();
        let _ = BCryptDestroyHash(hash);
        let _ = BCryptCloseAlgorithmProvider(alg, 0);
        finish_res.map_err(|e| format!("BCryptFinishHash failed: {e}"))?;

        let mut hex = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        Ok(hex)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bcrypt_sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_bytes(b"").unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_bytes(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
