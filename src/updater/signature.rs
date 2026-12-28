//! Pure-Rust RFC 8032 Ed25519 + Minisign signature verification and signing (0 extra crates).
//!
//! Supports standard Minisign public keys (`RW...`) and 4-line signatures (both `"Ed"` pure
//! Ed25519 and `"ED"` BLAKE2b-512 prehashed), with strict trusted-comment binding to
//! `version:<semver>` and `kind:<installer|portable|notes>` so a signature for one artifact
//! or version can never be replayed for another.

#![allow(dead_code)]

use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Built-in Minisign public key. Override at build time via `GLASSVIEW_UPDATE_PUBLIC_KEY`
/// or commit the generated `RW...` public key string here once a release keypair is created
/// with `cargo run --bin glassview-signer -- keygen`.
pub const DEFAULT_UPDATE_PUBLIC_KEY: &str = "";

pub fn configured_public_key() -> Option<&'static str> {
    if let Some(env_key) = option_env!("GLASSVIEW_UPDATE_PUBLIC_KEY") {
        let trimmed = env_key.trim();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    let trimmed = DEFAULT_UPDATE_PUBLIC_KEY.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignatureOutcome {
    /// Verified against the configured Ed25519 public key with matching version & kind.
    Verified,
    /// No release signing public key has been baked into this build yet (dev / pre-key rollout).
    Unconfigured,
}

/// Verifies a file against the built-in public key (when configured).
pub fn verify_file_with_configured_key(
    path: &Path,
    signature_str: Option<&str>,
    expected_version: &str,
    expected_kind: &str,
) -> Result<SignatureOutcome, String> {
    let Some(pubkey_str) = configured_public_key() else {
        return Ok(SignatureOutcome::Unconfigured);
    };
    let sig_str = signature_str
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("缺少 {expected_kind} 的 Ed25519 更新签名"))?;
    verify_file_minisign(path, sig_str, pubkey_str, expected_version, expected_kind)?;
    Ok(SignatureOutcome::Verified)
}

/// Verifies in-memory bytes (such as `release-notes.<locale>.json` payload) against the
/// built-in public key (when configured).
pub fn verify_bytes_with_configured_key(
    data: &[u8],
    signature_str: Option<&str>,
    expected_version: &str,
    expected_kind: &str,
) -> Result<SignatureOutcome, String> {
    let Some(pubkey_str) = configured_public_key() else {
        return Ok(SignatureOutcome::Unconfigured);
    };
    let sig_str = signature_str
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("缺少 {expected_kind} 的 Ed25519 更新签名"))?;
    verify_bytes_minisign(data, sig_str, pubkey_str, expected_version, expected_kind)?;
    Ok(SignatureOutcome::Verified)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MinisignPublicKey {
    pub key_id: [u8; 8],
    pub key: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MinisignSignature {
    pub prehashed: bool,
    pub key_id: [u8; 8],
    pub signature: [u8; 64],
    pub trusted_comment: String,
    pub global_signature: [u8; 64],
}

/// Parses a Minisign public key (either a 2-line `.pub` string or a single `RW...` base64 line).
pub fn parse_minisign_public_key(text: &str) -> Result<MinisignPublicKey, String> {
    let b64 = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("untrusted comment:"))
        .ok_or_else(|| "更新公钥为空".to_string())?;
    let raw = base64_decode(b64).map_err(|e| format!("更新公钥 Base64 无效: {e}"))?;
    if raw.len() != 42 || &raw[0..2] != b"Ed" {
        return Err("更新公钥格式无效（需要标准 Minisign Ed25519 公钥）".to_string());
    }
    let mut key_id = [0u8; 8];
    let mut key = [0u8; 32];
    key_id.copy_from_slice(&raw[2..10]);
    key.copy_from_slice(&raw[10..42]);
    Ok(MinisignPublicKey { key_id, key })
}

/// Formats a `MinisignPublicKey` into its canonical single-line Base64 (`RW...`) string.
pub fn encode_minisign_public_key(pk: &MinisignPublicKey) -> String {
    let mut raw = [0u8; 42];
    raw[0..2].copy_from_slice(b"Ed");
    raw[2..10].copy_from_slice(&pk.key_id);
    raw[10..42].copy_from_slice(&pk.key);
    base64_encode(&raw)
}

/// Parses a Minisign signature given either as raw 4-line text or as Base64-encoded 4-line text
/// (the format embedded in `latest.json` / `latest-v2.json` / `release-notes.<locale>.json`).
pub fn parse_minisign_signature(input: &str) -> Result<MinisignSignature, String> {
    let trimmed = input.trim();
    let owned;
    let text = if trimmed.contains("untrusted comment:") && trimmed.contains("trusted comment:") {
        trimmed
    } else {
        let decoded =
            base64_decode(trimmed).map_err(|e| format!("更新签名 Base64 解码失败: {e}"))?;
        owned = String::from_utf8(decoded).map_err(|_| "更新签名内容不是有效 UTF-8".to_string())?;
        owned.trim()
    };

    let lines: Vec<&str> = text
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty())
        .collect();
    if lines.len() < 4 {
        return Err("更新签名缺少完整的 4 行 Minisign 结构".to_string());
    }
    if !lines[0].starts_with("untrusted comment:") {
        return Err("更新签名第 1 行缺少 untrusted comment".to_string());
    }
    let sig_raw =
        base64_decode(lines[1].trim()).map_err(|e| format!("更新签名主段 Base64 无效: {e}"))?;
    if sig_raw.len() != 74 {
        return Err("更新签名主段长度无效".to_string());
    }
    let prehashed = match &sig_raw[0..2] {
        b"Ed" => false,
        b"ED" => true,
        _ => return Err("更新签名算法不受支持（仅支持 Ed / ED）".to_string()),
    };
    let mut key_id = [0u8; 8];
    let mut signature = [0u8; 64];
    key_id.copy_from_slice(&sig_raw[2..10]);
    signature.copy_from_slice(&sig_raw[10..74]);

    let trusted_comment = lines[2]
        .strip_prefix("trusted comment:")
        .ok_or_else(|| "更新签名缺少 trusted comment".to_string())?
        .trim_start()
        .to_string();

    let global_raw =
        base64_decode(lines[3].trim()).map_err(|e| format!("更新签名全局段 Base64 无效: {e}"))?;
    if global_raw.len() != 64 {
        return Err("更新签名全局段长度无效".to_string());
    }
    let mut global_signature = [0u8; 64];
    global_signature.copy_from_slice(&global_raw);

    Ok(MinisignSignature {
        prehashed,
        key_id,
        signature,
        trusted_comment,
        global_signature,
    })
}

/// Verifies a file on disk against a Minisign signature, checking key ID, Ed25519 payload
/// signature, Ed25519 global trusted-comment signature, and `version:` / `kind:` bindings.
pub fn verify_file_minisign(
    path: &Path,
    signature_str: &str,
    pubkey_str: &str,
    expected_version: &str,
    expected_kind: &str,
) -> Result<(), String> {
    let pk = parse_minisign_public_key(pubkey_str)?;
    let sig = parse_minisign_signature(signature_str)?;
    verify_common_headers(&pk, &sig, expected_version, expected_kind)?;

    let mut file = File::open(path).map_err(|e| format!("无法打开待验签文件: {e}"))?;
    if sig.prehashed {
        let mut hasher = Blake2b512::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = file
                .read(&mut buf)
                .map_err(|e| format!("读取待验签文件失败: {e}"))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        let digest = hasher.finalize();
        if !ed25519_verify(&pk.key, &digest, &sig.signature) {
            return Err("更新文件 Ed25519 (prehashed) 签名校验失败".to_string());
        }
    } else {
        let mut data = Vec::new();
        file.read_to_end(&mut data)
            .map_err(|e| format!("读取待验签文件失败: {e}"))?;
        if !ed25519_verify(&pk.key, &data, &sig.signature) {
            return Err("更新文件 Ed25519 签名校验失败".to_string());
        }
    }
    Ok(())
}

/// Verifies an in-memory byte slice against a Minisign signature with version & kind binding.
pub fn verify_bytes_minisign(
    data: &[u8],
    signature_str: &str,
    pubkey_str: &str,
    expected_version: &str,
    expected_kind: &str,
) -> Result<(), String> {
    let pk = parse_minisign_public_key(pubkey_str)?;
    let sig = parse_minisign_signature(signature_str)?;
    verify_common_headers(&pk, &sig, expected_version, expected_kind)?;

    let ok = if sig.prehashed {
        let digest = blake2b_512(data);
        ed25519_verify(&pk.key, &digest, &sig.signature)
    } else {
        ed25519_verify(&pk.key, data, &sig.signature)
    };
    if !ok {
        return Err("更新内容 Ed25519 签名校验失败".to_string());
    }
    Ok(())
}

fn verify_common_headers(
    pk: &MinisignPublicKey,
    sig: &MinisignSignature,
    expected_version: &str,
    expected_kind: &str,
) -> Result<(), String> {
    if sig.key_id != pk.key_id {
        return Err("更新签名密钥 ID 与内置公钥不匹配".to_string());
    }
    // Global signature signs `signature (64 bytes) || trusted_comment_bytes`.
    let mut global_msg = Vec::with_capacity(64 + sig.trusted_comment.len());
    global_msg.extend_from_slice(&sig.signature);
    global_msg.extend_from_slice(sig.trusted_comment.as_bytes());
    if !ed25519_verify(&pk.key, &global_msg, &sig.global_signature) {
        return Err("更新签名可信注释校验失败".to_string());
    }

    let clean_ver = expected_version.trim().trim_start_matches(['v', 'V']);
    let mut saw_version = false;
    let mut saw_kind = false;
    for token in sig.trusted_comment.split_whitespace() {
        if let Some(v) = token.strip_prefix("version:") {
            if v != clean_ver {
                return Err(format!(
                    "更新签名绑定的版本 ({v}) 与目标版本 ({clean_ver}) 不一致"
                ));
            }
            saw_version = true;
        } else if let Some(k) = token.strip_prefix("kind:") {
            if k != expected_kind {
                return Err(format!(
                    "更新签名绑定的文件类型 ({k}) 与期望类型 ({expected_kind}) 不一致"
                ));
            }
            saw_kind = true;
        }
    }
    if !saw_version {
        return Err("更新签名缺少 version 绑定声明".to_string());
    }
    if !saw_kind {
        return Err("更新签名缺少 kind 绑定声明".to_string());
    }
    Ok(())
}

/// Produces a standard Minisign 4-line prehashed (`ED`) signature text using an Ed25519 seed
/// and 8-byte key ID, with `version:` and `kind:` bound inside the trusted comment.
pub fn sign_bytes_minisign(
    seed: &[u8; 32],
    key_id: [u8; 8],
    data: &[u8],
    version: &str,
    kind: &str,
    file_name: &str,
) -> String {
    let clean_ver = version.trim().trim_start_matches(['v', 'V']);
    let digest = blake2b_512(data);
    let sig = ed25519_sign(seed, &digest);

    let mut sig_blob = [0u8; 74];
    sig_blob[0..2].copy_from_slice(b"ED");
    sig_blob[2..10].copy_from_slice(&key_id);
    sig_blob[10..74].copy_from_slice(&sig);

    let trusted_comment = if file_name.is_empty() {
        format!("version:{clean_ver}\tkind:{kind}")
    } else {
        format!("version:{clean_ver}\tkind:{kind}\tfile:{file_name}")
    };

    let mut global_msg = Vec::with_capacity(64 + trusted_comment.len());
    global_msg.extend_from_slice(&sig);
    global_msg.extend_from_slice(trusted_comment.as_bytes());
    let global_sig = ed25519_sign(seed, &global_msg);

    format!(
        "untrusted comment: signature from glassview update signer\n{}\ntrusted comment: {}\n{}\n",
        base64_encode(&sig_blob),
        trusted_comment,
        base64_encode(&global_sig)
    )
}

/// Encodes a 4-line Minisign signature into a single-line Base64 string for JSON manifests.
pub fn encode_minisign_for_json(minisign_text: &str) -> String {
    base64_encode(minisign_text.as_bytes())
}

/// Encodes an unencrypted GlassView/Minisign signing secret (`GSK1` + key_id + 32-byte seed).
pub fn encode_secret_key(key_id: [u8; 8], seed: [u8; 32]) -> String {
    let mut raw = [0u8; 44];
    raw[0..4].copy_from_slice(b"GSK1");
    raw[4..12].copy_from_slice(&key_id);
    raw[12..44].copy_from_slice(&seed);
    base64_encode(&raw)
}

/// Parses either a `GSK1` signing key or an unencrypted standard Minisign secret key (`RW...`,
/// `kdf_alg == [0, 0]`).
pub fn parse_secret_key(input: &str) -> Result<([u8; 8], [u8; 32]), String> {
    let b64 = input
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("untrusted comment:"))
        .ok_or_else(|| "签名私钥为空".to_string())?;
    let raw = base64_decode(b64).map_err(|e| format!("签名私钥 Base64 无效: {e}"))?;

    if raw.len() == 44 && &raw[0..4] == b"GSK1" {
        let mut key_id = [0u8; 8];
        let mut seed = [0u8; 32];
        key_id.copy_from_slice(&raw[4..12]);
        seed.copy_from_slice(&raw[12..44]);
        return Ok((key_id, seed));
    }

    // Standard unencrypted Minisign secret key (158 bytes: "Ed" + "\0\0" + "B2" + salt[32] +
    // ops[8] + mem[8] + key_id[8] + sk[64] + chk[32]).
    if raw.len() == 158 && &raw[0..2] == b"Ed" {
        if &raw[2..4] != b"\0\0" {
            return Err(
                "暂不支持加密的 Minisign 私钥，请使用无密码私钥或 glassview-signer keygen 生成"
                    .to_string(),
            );
        }
        let mut key_id = [0u8; 8];
        let mut seed = [0u8; 32];
        key_id.copy_from_slice(&raw[54..62]);
        seed.copy_from_slice(&raw[62..94]);
        return Ok((key_id, seed));
    }

    Err("无法识别签名私钥格式（需要 glassview-signer keygen 或无密码 Minisign 私钥）".to_string())
}

// ============================================================================
// Pure-Rust RFC 8032 Ed25519 (GF(2^255 - 19), Extended Twisted Edwards)
// ============================================================================

pub fn ed25519_public_key(seed: &[u8; 32]) -> [u8; 32] {
    let h = sha512(seed);
    let mut a = [0u8; 32];
    a.copy_from_slice(&h[0..32]);
    a[0] &= 248;
    a[31] &= 127;
    a[31] |= 64;
    ge_scalarmult_base(&a).to_bytes()
}

pub fn ed25519_sign(seed: &[u8; 32], message: &[u8]) -> [u8; 64] {
    let h = sha512(seed);
    let mut a = [0u8; 32];
    a.copy_from_slice(&h[0..32]);
    a[0] &= 248;
    a[31] &= 127;
    a[31] |= 64;
    let prefix = &h[32..64];
    let pk = ge_scalarmult_base(&a).to_bytes();

    let mut r_hasher = Sha512::new();
    r_hasher.update(prefix);
    r_hasher.update(message);
    let r = sc_reduce(&r_hasher.finalize());
    let r_point = ge_scalarmult_base(&r).to_bytes();

    let mut k_hasher = Sha512::new();
    k_hasher.update(&r_point);
    k_hasher.update(&pk);
    k_hasher.update(message);
    let k = sc_reduce(&k_hasher.finalize());

    let s = sc_muladd(&k, &a, &r);
    let mut sig = [0u8; 64];
    sig[0..32].copy_from_slice(&r_point);
    sig[32..64].copy_from_slice(&s);
    sig
}

pub fn ed25519_verify(public_key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
    let mut r_bytes = [0u8; 32];
    let mut s_bytes = [0u8; 32];
    r_bytes.copy_from_slice(&signature[0..32]);
    s_bytes.copy_from_slice(&signature[32..64]);

    // RFC 8032 §5.1.7: S MUST be strictly less than group order L.
    if !sc_is_canonical(&s_bytes) {
        return false;
    }
    let Some(a_point) = ExtendedPoint::from_bytes(public_key) else {
        return false;
    };
    let Some(r_point) = ExtendedPoint::from_bytes(&r_bytes) else {
        return false;
    };

    let mut k_hasher = Sha512::new();
    k_hasher.update(&r_bytes);
    k_hasher.update(public_key);
    k_hasher.update(message);
    let k = sc_reduce(&k_hasher.finalize());

    let lhs = ge_scalarmult_base(&s_bytes);
    let rhs = r_point.add(&a_point.scalarmult(&k));
    lhs.to_bytes() == rhs.to_bytes()
}

// Field element mod p = 2^255 - 19 in 5 radix-2^51 limbs.
#[derive(Clone, Copy, Debug)]
struct Fe([u64; 5]);

const MASK51: u64 = (1u64 << 51) - 1;

impl Fe {
    const ZERO: Fe = Fe([0, 0, 0, 0, 0]);
    const ONE: Fe = Fe([1, 0, 0, 0, 0]);
    // d = -121665 / 121666 mod p
    const D: Fe = Fe([
        929955233495203,
        466365720129213,
        1662059464998953,
        2033849074728123,
        1442794654840575,
    ]);
    // 2*d mod p
    const D2: Fe = Fe([
        1859910466990425,
        932731440258426,
        1072319116312658,
        1815898335770999,
        633789495995903,
    ]);
    // sqrt(-1) = 2^((p-1)/4) mod p
    const SQRT_M1: Fe = Fe([
        1718705420411056,
        234908883556509,
        2233514472574048,
        2117202627021982,
        765476049583133,
    ]);

    fn from_bytes_canonical(b: &[u8; 32]) -> Option<(Fe, u8)> {
        let sign = b[31] >> 7;
        let mut clean = *b;
        clean[31] &= 0x7f;

        // Reject y >= 2^255 - 19 (non-canonical field encoding).
        let w0 = u64::from_le_bytes(clean[0..8].try_into().unwrap());
        let w1 = u64::from_le_bytes(clean[8..16].try_into().unwrap());
        let w2 = u64::from_le_bytes(clean[16..24].try_into().unwrap());
        let w3 = u64::from_le_bytes(clean[24..32].try_into().unwrap());
        if w3 == 0x7fff_ffff_ffff_ffff && w2 == u64::MAX && w1 == u64::MAX && w0 >= u64::MAX - 18 {
            return None;
        }

        let l0 = w0 & MASK51;
        let l1 = ((w0 >> 51) | (w1 << 13)) & MASK51;
        let l2 = ((w1 >> 38) | (w2 << 26)) & MASK51;
        let l3 = ((w2 >> 25) | (w3 << 39)) & MASK51;
        let l4 = (w3 >> 12) & MASK51;
        Some((Fe([l0, l1, l2, l3, l4]), sign))
    }

    fn reduce(&self) -> Fe {
        let mut t = self.0;
        let mut c = t[0] >> 51;
        t[0] &= MASK51;
        t[1] += c;
        c = t[1] >> 51;
        t[1] &= MASK51;
        t[2] += c;
        c = t[2] >> 51;
        t[2] &= MASK51;
        t[3] += c;
        c = t[3] >> 51;
        t[3] &= MASK51;
        t[4] += c;
        c = t[4] >> 51;
        t[4] &= MASK51;
        t[0] += c * 19;
        c = t[0] >> 51;
        t[0] &= MASK51;
        t[1] += c;

        // Conditional subtraction of p = 2^255 - 19
        let mut s = [0u64; 5];
        let mut q = (t[0] + 19) >> 51;
        q = (t[1] + q) >> 51;
        q = (t[2] + q) >> 51;
        q = (t[3] + q) >> 51;
        q = (t[4] + q) >> 51;

        t[0] += 19 * q;
        let c0 = t[0] >> 51;
        s[0] = t[0] & MASK51;
        t[1] += c0;
        let c1 = t[1] >> 51;
        s[1] = t[1] & MASK51;
        t[2] += c1;
        let c2 = t[2] >> 51;
        s[2] = t[2] & MASK51;
        t[3] += c2;
        let c3 = t[3] >> 51;
        s[3] = t[3] & MASK51;
        t[4] += c3;
        s[4] = t[4] & MASK51;
        Fe(s)
    }

    fn to_bytes(self) -> [u8; 32] {
        let t = self.reduce().0;
        let w0 = t[0] | (t[1] << 51);
        let w1 = (t[1] >> 13) | (t[2] << 38);
        let w2 = (t[2] >> 26) | (t[3] << 25);
        let w3 = (t[3] >> 39) | (t[4] << 12);
        let mut out = [0u8; 32];
        out[0..8].copy_from_slice(&w0.to_le_bytes());
        out[8..16].copy_from_slice(&w1.to_le_bytes());
        out[16..24].copy_from_slice(&w2.to_le_bytes());
        out[24..32].copy_from_slice(&w3.to_le_bytes());
        out
    }

    fn add(&self, rhs: &Fe) -> Fe {
        Fe([
            self.0[0] + rhs.0[0],
            self.0[1] + rhs.0[1],
            self.0[2] + rhs.0[2],
            self.0[3] + rhs.0[3],
            self.0[4] + rhs.0[4],
        ])
        .reduce()
    }

    fn sub(&self, rhs: &Fe) -> Fe {
        let a = self.reduce().0;
        let b = rhs.reduce().0;
        // Add 2*p to keep every limb strictly positive before reducing.
        const P0: u64 = 0x7ffffffffffed * 2;
        const P1: u64 = 0x7ffffffffffff * 2;
        Fe([
            a[0] + P0 - b[0],
            a[1] + P1 - b[1],
            a[2] + P1 - b[2],
            a[3] + P1 - b[3],
            a[4] + P1 - b[4],
        ])
        .reduce()
    }

    fn neg(&self) -> Fe {
        Fe::ZERO.sub(self)
    }

    fn mul(&self, rhs: &Fe) -> Fe {
        let a = self.0;
        let b = rhs.0;
        let a0 = a[0] as u128;
        let a1 = a[1] as u128;
        let a2 = a[2] as u128;
        let a3 = a[3] as u128;
        let a4 = a[4] as u128;
        let b0 = b[0] as u128;
        let b1 = b[1] as u128;
        let b2 = b[2] as u128;
        let b3 = b[3] as u128;
        let b4 = b[4] as u128;
        let b1_19 = b1 * 19;
        let b2_19 = b2 * 19;
        let b3_19 = b3 * 19;
        let b4_19 = b4 * 19;

        let c0 = a0 * b0 + a1 * b4_19 + a2 * b3_19 + a3 * b2_19 + a4 * b1_19;
        let mut c1 = a0 * b1 + a1 * b0 + a2 * b4_19 + a3 * b3_19 + a4 * b2_19;
        let mut c2 = a0 * b2 + a1 * b1 + a2 * b0 + a3 * b4_19 + a4 * b3_19;
        let mut c3 = a0 * b3 + a1 * b2 + a2 * b1 + a3 * b0 + a4 * b4_19;
        let mut c4 = a0 * b4 + a1 * b3 + a2 * b2 + a3 * b1 + a4 * b0;

        c1 += c0 >> 51;
        let mut r0 = (c0 as u64) & MASK51;
        c2 += c1 >> 51;
        let mut r1 = (c1 as u64) & MASK51;
        c3 += c2 >> 51;
        let r2 = (c2 as u64) & MASK51;
        c4 += c3 >> 51;
        let r3 = (c3 as u64) & MASK51;
        let carry = c4 >> 51;
        let r4 = (c4 as u64) & MASK51;
        let r0_wide = (r0 as u128) + carry * 19;
        r0 = (r0_wide as u64) & MASK51;
        r1 += (r0_wide >> 51) as u64;
        Fe([r0, r1, r2, r3, r4]).reduce()
    }

    fn square(&self) -> Fe {
        self.mul(self)
    }

    fn pow_n_squares(&self, n: usize) -> Fe {
        let mut r = *self;
        for _ in 0..n {
            r = r.square();
        }
        r
    }

    /// Computes `self^(2^252 - 3)` used in both inversion and square-root decoding.
    fn pow22523(&self) -> Fe {
        let t0 = self.square();
        let t1 = t0.pow_n_squares(2);
        let t2 = self.mul(&t1);
        let t3 = t0.mul(&t2);
        let t4 = t3.square();
        let t5 = t2.mul(&t4);
        let t6 = t5.pow_n_squares(5);
        let t7 = t6.mul(&t5);
        let t8 = t7.pow_n_squares(10);
        let t9 = t8.mul(&t7);
        let t10 = t9.pow_n_squares(20);
        let t11 = t10.mul(&t9);
        let t12 = t11.pow_n_squares(10);
        let t13 = t12.mul(&t7);
        let t14 = t13.pow_n_squares(50);
        let t15 = t14.mul(&t13);
        let t16 = t15.pow_n_squares(100);
        let t17 = t16.mul(&t15);
        let t18 = t17.pow_n_squares(50);
        let t19 = t18.mul(&t13);
        let t20 = t19.pow_n_squares(2);
        t20.mul(self)
    }

    fn invert(&self) -> Fe {
        // a^(p-2) = a^(2^255 - 21) = (a^(2^252 - 3))^8 * a^3 ... computed via standard chain:
        let t0 = self.square();
        let t1 = t0.pow_n_squares(2);
        let t2 = self.mul(&t1);
        let t3 = t0.mul(&t2);
        let t4 = t3.square();
        let t5 = t2.mul(&t4);
        let t6 = t5.pow_n_squares(5);
        let t7 = t6.mul(&t5);
        let t8 = t7.pow_n_squares(10);
        let t9 = t8.mul(&t7);
        let t10 = t9.pow_n_squares(20);
        let t11 = t10.mul(&t9);
        let t12 = t11.pow_n_squares(10);
        let t13 = t12.mul(&t7);
        let t14 = t13.pow_n_squares(50);
        let t15 = t14.mul(&t13);
        let t16 = t15.pow_n_squares(100);
        let t17 = t16.mul(&t15);
        let t18 = t17.pow_n_squares(50);
        let t19 = t18.mul(&t13);
        let t20 = t19.pow_n_squares(5);
        t20.mul(&t3)
    }

    fn is_zero(&self) -> bool {
        self.to_bytes() == [0u8; 32]
    }

    fn is_negative(&self) -> u8 {
        self.to_bytes()[0] & 1
    }
}

#[derive(Clone, Copy)]
struct ExtendedPoint {
    x: Fe,
    y: Fe,
    z: Fe,
    t: Fe,
}

impl ExtendedPoint {
    const IDENTITY: ExtendedPoint = ExtendedPoint {
        x: Fe::ZERO,
        y: Fe::ONE,
        z: Fe::ONE,
        t: Fe::ZERO,
    };

    fn basepoint() -> ExtendedPoint {
        // Standard RFC 8032 basepoint B (y = 4/5 mod p, positive even x)
        let by = Fe([4, 0, 0, 0, 0]).mul(&Fe([5, 0, 0, 0, 0]).invert());
        let mut enc = by.to_bytes();
        enc[31] &= 0x7f; // x is even
        ExtendedPoint::from_bytes(&enc).expect("Ed25519 basepoint must decode")
    }

    fn from_bytes(bytes: &[u8; 32]) -> Option<ExtendedPoint> {
        let (y, sign) = Fe::from_bytes_canonical(bytes)?;
        let y2 = y.square();
        let u = y2.sub(&Fe::ONE); // y^2 - 1
        let v = Fe::D.mul(&y2).add(&Fe::ONE); // d*y^2 + 1
        let v3 = v.square().mul(&v);
        let v7 = v3.square().mul(&v);
        // x = u * v^3 * (u * v^7)^((p-5)/8)
        let mut x = u.mul(&v3).mul(&u.mul(&v7).pow22523());
        let vx2 = v.mul(&x.square());
        if vx2.sub(&u).is_zero() {
            // ok
        } else if vx2.add(&u).is_zero() {
            x = x.mul(&Fe::SQRT_M1);
        } else {
            return None;
        }
        if x.is_zero() && sign == 1 {
            return None;
        }
        if x.is_negative() != sign {
            x = x.neg();
        }
        let t = x.mul(&y);
        Some(ExtendedPoint {
            x,
            y,
            z: Fe::ONE,
            t,
        })
    }

    fn to_bytes(self) -> [u8; 32] {
        let recip = self.z.invert();
        let x = self.x.mul(&recip);
        let y = self.y.mul(&recip);
        let mut out = y.to_bytes();
        out[31] ^= x.is_negative() << 7;
        out
    }

    fn double(&self) -> ExtendedPoint {
        let a = self.x.square();
        let b = self.y.square();
        let c = self.z.square();
        let c = c.add(&c);
        let h = a.add(&b);
        let e = h.sub(&self.x.add(&self.y).square());
        let g = a.sub(&b);
        let f = c.add(&g);
        ExtendedPoint {
            x: e.mul(&f),
            y: g.mul(&h),
            z: f.mul(&g),
            t: e.mul(&h),
        }
    }

    fn add(&self, other: &ExtendedPoint) -> ExtendedPoint {
        let a = self.y.sub(&self.x).mul(&other.y.sub(&other.x));
        let b = self.y.add(&self.x).mul(&other.y.add(&other.x));
        let c = self.t.mul(&Fe::D2).mul(&other.t);
        let d = self.z.mul(&other.z);
        let d = d.add(&d);
        let e = b.sub(&a);
        let f = d.sub(&c);
        let g = d.add(&c);
        let h = b.add(&a);
        ExtendedPoint {
            x: e.mul(&f),
            y: g.mul(&h),
            z: f.mul(&g),
            t: e.mul(&h),
        }
    }

    fn scalarmult(&self, scalar: &[u8; 32]) -> ExtendedPoint {
        let mut acc = ExtendedPoint::IDENTITY;
        let mut base = *self;
        for &byte in scalar {
            for bit in 0..8 {
                if (byte >> bit) & 1 == 1 {
                    acc = acc.add(&base);
                }
                base = base.double();
            }
        }
        acc
    }
}

fn ge_scalarmult_base(scalar: &[u8; 32]) -> ExtendedPoint {
    ExtendedPoint::basepoint().scalarmult(scalar)
}

// Group order L = 2^252 + 27742317777372353535851937790883648493 (little-endian 4 x u64)
const L_WORDS: [u64; 4] = [
    0x5812_631a_5cf5_d3ed,
    0x14de_f9de_a2f7_9cd6,
    0x0000_0000_0000_0000,
    0x1000_0000_0000_0000,
];

fn sc_is_canonical(s: &[u8; 32]) -> bool {
    let w = [
        u64::from_le_bytes(s[0..8].try_into().unwrap()),
        u64::from_le_bytes(s[8..16].try_into().unwrap()),
        u64::from_le_bytes(s[16..24].try_into().unwrap()),
        u64::from_le_bytes(s[24..32].try_into().unwrap()),
    ];
    for i in (0..4).rev() {
        if w[i] < L_WORDS[i] {
            return true;
        }
        if w[i] > L_WORDS[i] {
            return false;
        }
    }
    false
}

/// Reduces an arbitrary 512-bit little-endian integer modulo L via exact bitwise long division.
fn sc_reduce_words(words: &[u64; 8]) -> [u8; 32] {
    let mut rem = [0u64; 5]; // 256+ bits remainder
    for bit_idx in (0..512).rev() {
        // rem <<= 1
        let mut carry = (words[bit_idx / 64] >> (bit_idx % 64)) & 1;
        for w in &mut rem {
            let next_carry = *w >> 63;
            *w = (*w << 1) | carry;
            carry = next_carry;
        }
        // If rem >= L, rem -= L
        if cmp_5_with_l(&rem) {
            let mut borrow = 0u128;
            for i in 0..4 {
                let lhs = rem[i] as u128;
                let rhs = L_WORDS[i] as u128 + borrow;
                if lhs >= rhs {
                    rem[i] = (lhs - rhs) as u64;
                    borrow = 0;
                } else {
                    rem[i] = ((1u128 << 64) + lhs - rhs) as u64;
                    borrow = 1;
                }
            }
            rem[4] = rem[4].wrapping_sub(borrow as u64);
        }
    }
    let mut out = [0u8; 32];
    for i in 0..4 {
        out[i * 8..(i + 1) * 8].copy_from_slice(&rem[i].to_le_bytes());
    }
    out
}

fn cmp_5_with_l(rem: &[u64; 5]) -> bool {
    if rem[4] > 0 {
        return true;
    }
    for i in (0..4).rev() {
        if rem[i] > L_WORDS[i] {
            return true;
        }
        if rem[i] < L_WORDS[i] {
            return false;
        }
    }
    true
}

fn sc_reduce(h: &[u8; 64]) -> [u8; 32] {
    let mut words = [0u64; 8];
    for i in 0..8 {
        words[i] = u64::from_le_bytes(h[i * 8..(i + 1) * 8].try_into().unwrap());
    }
    sc_reduce_words(&words)
}

fn sc_muladd(a: &[u8; 32], b: &[u8; 32], c: &[u8; 32]) -> [u8; 32] {
    let mut aw = [0u64; 4];
    let mut bw = [0u64; 4];
    let mut cw = [0u64; 4];
    for i in 0..4 {
        aw[i] = u64::from_le_bytes(a[i * 8..(i + 1) * 8].try_into().unwrap());
        bw[i] = u64::from_le_bytes(b[i * 8..(i + 1) * 8].try_into().unwrap());
        cw[i] = u64::from_le_bytes(c[i * 8..(i + 1) * 8].try_into().unwrap());
    }
    let mut prod = [0u64; 8];
    for i in 0..4 {
        let mut carry = 0u128;
        for j in 0..4 {
            let sum = (aw[i] as u128) * (bw[j] as u128) + (prod[i + j] as u128) + carry;
            prod[i + j] = sum as u64;
            carry = sum >> 64;
        }
        prod[i + 4] = prod[i + 4].wrapping_add(carry as u64);
    }
    let mut carry = 0u128;
    for i in 0..4 {
        let sum = (prod[i] as u128) + (cw[i] as u128) + carry;
        prod[i] = sum as u64;
        carry = sum >> 64;
    }
    for word in &mut prod[4..] {
        let sum = (*word as u128) + carry;
        *word = sum as u64;
        carry = sum >> 64;
    }
    sc_reduce_words(&prod)
}

// ============================================================================
// Pure-Rust SHA-512 (FIPS 180-4)
// ============================================================================

struct Sha512 {
    state: [u64; 8],
    buf: [u8; 128],
    buf_len: usize,
    total_bytes: u128,
}

const SHA512_K: [u64; 80] = [
    0x428a2f98d728ae22,
    0x7137449123ef65cd,
    0xb5c0fbcfec4d3b2f,
    0xe9b5dba58189dbbc,
    0x3956c25bf348b538,
    0x59f111f1b605d019,
    0x923f82a4af194f9b,
    0xab1c5ed5da6d8118,
    0xd807aa98a3030242,
    0x12835b0145706fbe,
    0x243185be4ee4b28c,
    0x550c7dc3d5ffb4e2,
    0x72be5d74f27b896f,
    0x80deb1fe3b1696b1,
    0x9bdc06a725c71235,
    0xc19bf174cf692694,
    0xe49b69c19ef14ad2,
    0xefbe4786384f25e3,
    0x0fc19dc68b8cd5b5,
    0x240ca1cc77ac9c65,
    0x2de92c6f592b0275,
    0x4a7484aa6ea6e483,
    0x5cb0a9dcbd41fbd4,
    0x76f988da831153b5,
    0x983e5152ee66dfab,
    0xa831c66d2db43210,
    0xb00327c898fb213f,
    0xbf597fc7beef0ee4,
    0xc6e00bf33da88fc2,
    0xd5a79147930aa725,
    0x06ca6351e003826f,
    0x142929670a0e6e70,
    0x27b70a8546d22ffc,
    0x2e1b21385c26c926,
    0x4d2c6dfc5ac42aed,
    0x53380d139d95b3df,
    0x650a73548baf63de,
    0x766a0abb3c77b2a8,
    0x81c2c92e47edaee6,
    0x92722c851482353b,
    0xa2bfe8a14cf10364,
    0xa81a664bbc423001,
    0xc24b8b70d0f89791,
    0xc76c51a30654be30,
    0xd192e819d6ef5218,
    0xd69906245565a910,
    0xf40e35855771202a,
    0x106aa07032bbd1b8,
    0x19a4c116b8d2d0c8,
    0x1e376c085141ab53,
    0x2748774cdf8eeb99,
    0x34b0bcb5e19b48a8,
    0x391c0cb3c5c95a63,
    0x4ed8aa4ae3418acb,
    0x5b9cca4f7763e373,
    0x682e6ff3d6b2b8a3,
    0x748f82ee5defb2fc,
    0x78a5636f43172f60,
    0x84c87814a1f0ab72,
    0x8cc702081a6439ec,
    0x90befffa23631e28,
    0xa4506cebde82bde9,
    0xbef9a3f7b2c67915,
    0xc67178f2e372532b,
    0xca273eceea26619c,
    0xd186b8c721c0c207,
    0xeada7dd6cde0eb1e,
    0xf57d4f7fee6ed178,
    0x06f067aa72176fba,
    0x0a637dc5a2c898a6,
    0x113f9804bef90dae,
    0x1b710b35131c471b,
    0x28db77f523047d84,
    0x32caab7b40c72493,
    0x3c9ebe0a15c9bebc,
    0x431d67c49c100d4c,
    0x4cc5d4becb3e42b6,
    0x597f299cfc657e2a,
    0x5fcb6fab3ad6faec,
    0x6c44198c4a475817,
];

impl Sha512 {
    fn new() -> Self {
        Self {
            state: [
                0x6a09e667f3bcc908,
                0xbb67ae8584caa73b,
                0x3c6ef372fe94f82b,
                0xa54ff53a5f1d36f1,
                0x510e527fade682d1,
                0x9b05688c2b3e6c1f,
                0x1f83d9abfb41bd6b,
                0x5be0cd19137e2179,
            ],
            buf: [0u8; 128],
            buf_len: 0,
            total_bytes: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_bytes += data.len() as u128;
        if self.buf_len > 0 {
            let need = 128 - self.buf_len;
            let take = data.len().min(need);
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 128 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 128 {
            let mut block = [0u8; 128];
            block.copy_from_slice(&data[..128]);
            self.compress(&block);
            data = &data[128..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finalize(mut self) -> [u8; 64] {
        let bit_len = self.total_bytes * 8;
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 112 {
            self.buf[self.buf_len..128].fill(0);
            let block = self.buf;
            self.compress(&block);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..112].fill(0);
        self.buf[112..128].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        self.compress(&block);

        let mut out = [0u8; 64];
        for (i, w) in self.state.iter().enumerate() {
            out[i * 8..(i + 1) * 8].copy_from_slice(&w.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 128]) {
        let mut w = [0u64; 80];
        for i in 0..16 {
            w[i] = u64::from_be_bytes(block[i * 8..(i + 1) * 8].try_into().unwrap());
        }
        for i in 16..80 {
            let s0 = w[i - 15].rotate_right(1) ^ w[i - 15].rotate_right(8) ^ (w[i - 15] >> 7);
            let s1 = w[i - 2].rotate_right(19) ^ w[i - 2].rotate_right(61) ^ (w[i - 2] >> 6);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..80 {
            let s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA512_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        let delta = [a, b, c, d, e, f, g, h];
        for (slot, val) in self.state.iter_mut().zip(delta) {
            *slot = slot.wrapping_add(val);
        }
    }
}

fn sha512(data: &[u8]) -> [u8; 64] {
    let mut h = Sha512::new();
    h.update(data);
    h.finalize()
}

// ============================================================================
// Pure-Rust BLAKE2b-512 (RFC 7693) — required for standard Minisign "ED" mode
// ============================================================================

struct Blake2b512 {
    h: [u64; 8],
    buf: [u8; 128],
    buf_len: usize,
    total: u128,
}

const BLAKE2B_IV: [u64; 8] = [
    0x6a09e667f3bcc908,
    0xbb67ae8584caa73b,
    0x3c6ef372fe94f82b,
    0xa54ff53a5f1d36f1,
    0x510e527fade682d1,
    0x9b05688c2b3e6c1f,
    0x1f83d9abfb41bd6b,
    0x5be0cd19137e2179,
];

const BLAKE2B_SIGMA: [[usize; 16]; 12] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
    [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
    [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
    [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
    [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
    [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
    [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
    [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
];

impl Blake2b512 {
    fn new() -> Self {
        let mut h = BLAKE2B_IV;
        h[0] ^= 0x0101_0000 ^ 64; // unkeyed, digest length = 64
        Self {
            h,
            buf: [0u8; 128],
            buf_len: 0,
            total: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            if self.buf_len == 128 {
                self.total += 128;
                let block = self.buf;
                self.compress(&block, false);
                self.buf_len = 0;
            }
            let take = data.len().min(128 - self.buf_len);
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
        }
    }

    fn finalize(mut self) -> [u8; 64] {
        self.total += self.buf_len as u128;
        self.buf[self.buf_len..128].fill(0);
        let block = self.buf;
        self.compress(&block, true);
        let mut out = [0u8; 64];
        for (i, w) in self.h.iter().enumerate() {
            out[i * 8..(i + 1) * 8].copy_from_slice(&w.to_le_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 128], last: bool) {
        let mut m = [0u64; 16];
        for i in 0..16 {
            m[i] = u64::from_le_bytes(block[i * 8..(i + 1) * 8].try_into().unwrap());
        }
        let mut v = [0u64; 16];
        v[0..8].copy_from_slice(&self.h);
        v[8..16].copy_from_slice(&BLAKE2B_IV);
        v[12] ^= self.total as u64;
        v[13] ^= (self.total >> 64) as u64;
        if last {
            v[14] = !v[14];
        }

        #[inline]
        fn g(v: &mut [u64; 16], a: usize, b: usize, c: usize, d: usize, x: u64, y: u64) {
            v[a] = v[a].wrapping_add(v[b]).wrapping_add(x);
            v[d] = (v[d] ^ v[a]).rotate_right(32);
            v[c] = v[c].wrapping_add(v[d]);
            v[b] = (v[b] ^ v[c]).rotate_right(24);
            v[a] = v[a].wrapping_add(v[b]).wrapping_add(y);
            v[d] = (v[d] ^ v[a]).rotate_right(16);
            v[c] = v[c].wrapping_add(v[d]);
            v[b] = (v[b] ^ v[c]).rotate_right(63);
        }

        for s in &BLAKE2B_SIGMA {
            g(&mut v, 0, 4, 8, 12, m[s[0]], m[s[1]]);
            g(&mut v, 1, 5, 9, 13, m[s[2]], m[s[3]]);
            g(&mut v, 2, 6, 10, 14, m[s[4]], m[s[5]]);
            g(&mut v, 3, 7, 11, 15, m[s[6]], m[s[7]]);
            g(&mut v, 0, 5, 10, 15, m[s[8]], m[s[9]]);
            g(&mut v, 1, 6, 11, 12, m[s[10]], m[s[11]]);
            g(&mut v, 2, 7, 8, 13, m[s[12]], m[s[13]]);
            g(&mut v, 3, 4, 9, 14, m[s[14]], m[s[15]]);
        }
        for i in 0..8 {
            self.h[i] ^= v[i] ^ v[i + 8];
        }
    }
}

pub fn blake2b_512(data: &[u8]) -> [u8; 64] {
    let mut h = Blake2b512::new();
    h.update(data);
    h.finalize()
}

// ============================================================================
// Standard Base64 (RFC 4648)
// ============================================================================

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64_TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    let filtered: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !filtered.len().is_multiple_of(4) {
        return Err("Base64 长度不是 4 的倍数".to_string());
    }
    let mut out = Vec::with_capacity(filtered.len() / 4 * 3);
    for chunk in filtered.as_chunks::<4>().0 {
        let mut vals = [0u32; 4];
        let mut pad = 0usize;
        for (i, &b) in chunk.iter().enumerate() {
            if b == b'=' {
                if i < 2 || (i == 2 && chunk[3] != b'=') {
                    return Err("Base64 填充位置非法".to_string());
                }
                pad += 1;
                vals[i] = 0;
            } else {
                vals[i] = match b {
                    b'A'..=b'Z' => (b - b'A') as u32,
                    b'a'..=b'z' => (b - b'a' + 26) as u32,
                    b'0'..=b'9' => (b - b'0' + 52) as u32,
                    b'+' => 62,
                    b'/' => 63,
                    _ => return Err("包含非法 Base64 字符".to_string()),
                };
            }
        }
        let n = (vals[0] << 18) | (vals[1] << 12) | (vals[2] << 6) | vals[3];
        out.push(((n >> 16) & 0xff) as u8);
        if pad < 2 {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if pad == 0 {
            out.push((n & 0xff) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_to_bytes<const N: usize>(s: &str) -> [u8; N] {
        assert_eq!(s.len(), N * 2);
        let mut out = [0u8; N];
        for i in 0..N {
            out[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap();
        }
        out
    }

    fn bytes_to_hex(b: &[u8]) -> String {
        let mut s = String::with_capacity(b.len() * 2);
        for &byte in b {
            use std::fmt::Write;
            let _ = write!(&mut s, "{byte:02x}");
        }
        s
    }

    #[test]
    fn sha512_and_blake2b_match_official_vectors() {
        assert_eq!(
            bytes_to_hex(&sha512(b"abc")),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
        assert_eq!(
            bytes_to_hex(&blake2b_512(b"abc")),
            "ba80a53f981c4d0d6a2797b69f12f6e94c212f14685ac4b74b12bb6fdbffa2d17d87c5392aab792dc252d5de4533cc9518d38aa8dbf1925ab92386edd4009923"
        );
        assert_eq!(
            bytes_to_hex(&blake2b_512(b"")),
            "786a02f742015903c6c6fd852552d272912f4740e15847618a86e217f71f5419d25e1031afee585313896444934eb04b903a685b1448b755d56f701afe9be2ce"
        );
    }

    #[test]
    fn ed25519_matches_rfc8032_test_vectors() {
        // RFC 8032 §7.1 TEST 1 (empty message)
        let seed1: [u8; 32] =
            hex_to_bytes("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
        let pk1: [u8; 32] =
            hex_to_bytes("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
        let sig1: [u8; 64] = hex_to_bytes(
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155\
             5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        );
        assert_eq!(ed25519_public_key(&seed1), pk1);
        assert_eq!(ed25519_sign(&seed1, b""), sig1);
        assert!(ed25519_verify(&pk1, b"", &sig1));
        assert!(!ed25519_verify(&pk1, b"x", &sig1));

        // RFC 8032 §7.1 TEST 2 (1-byte message 0x72)
        let seed2: [u8; 32] =
            hex_to_bytes("4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb");
        let pk2: [u8; 32] =
            hex_to_bytes("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c");
        let sig2: [u8; 64] = hex_to_bytes(
            "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da\
             085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
        );
        assert_eq!(ed25519_public_key(&seed2), pk2);
        assert_eq!(ed25519_sign(&seed2, &[0x72]), sig2);
        assert!(ed25519_verify(&pk2, &[0x72], &sig2));

        // RFC 8032 §7.1 TEST 3 (2-byte message 0xaf82)
        let seed3: [u8; 32] =
            hex_to_bytes("c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7");
        let pk3: [u8; 32] =
            hex_to_bytes("fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025");
        let sig3: [u8; 64] = hex_to_bytes(
            "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac\
             18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
        );
        assert_eq!(ed25519_public_key(&seed3), pk3);
        assert_eq!(ed25519_sign(&seed3, &[0xaf, 0x82]), sig3);
        assert!(ed25519_verify(&pk3, &[0xaf, 0x82], &sig3));

        // Non-canonical S >= L must be rejected
        let mut bad_s = sig1;
        bad_s[32..64].fill(0xff);
        assert!(!ed25519_verify(&pk1, b"", &bad_s));
    }

    #[test]
    fn minisign_roundtrip_enforces_version_kind_and_tamper_resistance() {
        let seed = [0x42u8; 32];
        let key_id = [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
        let pk = MinisignPublicKey {
            key_id,
            key: ed25519_public_key(&seed),
        };
        let pub_str = encode_minisign_public_key(&pk);
        assert!(pub_str.starts_with("RW"));

        let sec_str = encode_secret_key(key_id, seed);
        let (parsed_id, parsed_seed) = parse_secret_key(&sec_str).unwrap();
        assert_eq!(parsed_id, key_id);
        assert_eq!(parsed_seed, seed);

        let payload = b"GlassView fake installer binary payload v0.4.0";
        let sig_txt = sign_bytes_minisign(
            &seed,
            key_id,
            payload,
            "0.4.0",
            "installer",
            "GlassViewSetup-0.4.0-x64.exe",
        );
        let sig_b64 = encode_minisign_for_json(&sig_txt);

        // Both raw 4-line text and JSON-embedded Base64 form must verify
        assert!(verify_bytes_minisign(payload, &sig_txt, &pub_str, "0.4.0", "installer").is_ok());
        assert!(verify_bytes_minisign(payload, &sig_b64, &pub_str, "0.4.0", "installer").is_ok());

        // Replay against another version or file kind must fail
        assert!(verify_bytes_minisign(payload, &sig_b64, &pub_str, "0.4.1", "installer").is_err());
        assert!(verify_bytes_minisign(payload, &sig_b64, &pub_str, "0.4.0", "notes").is_err());

        // Tampered payload must fail
        let mut tampered = payload.to_vec();
        tampered[0] ^= 1;
        assert!(
            verify_bytes_minisign(&tampered, &sig_b64, &pub_str, "0.4.0", "installer").is_err()
        );

        // Tampered trusted comment must fail
        let bad_comment = sig_txt.replace("version:0.4.0", "version:0.9.9");
        assert!(
            verify_bytes_minisign(payload, &bad_comment, &pub_str, "0.9.9", "installer").is_err()
        );
    }
}
