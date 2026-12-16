//! Native `OpenSSL` & `Digest` CRuby extensions backed by Contract Lock v2
//! (`host_crypto_op` / `host_random_bytes`) with pure-Rust fallbacks for
//! offline `wizer` snapshots, CBC ciphers, SHA-1/MD5, and unit tests.
//!
//! Contract Lock v2 `host_crypto_op` algorithms:
//!   1 = SHA256
//!   2 = SHA512
//!   3 = HMAC_SHA256
//!   4 = AES_256_GCM_ENC  (iv = [u16 iv_len LE][iv bytes][optional aad])
//!   5 = AES_256_GCM_DEC  (iv = [u16 iv_len LE][iv bytes][optional aad])
//!   6 = PBKDF2_SHA256    (iv = [u32 iterations LE][u32 dk_len LE], data = salt)
//!   7 = RS256_SIGN       (key = PKCS#8 DER, data = signing input)
//!   8 = RS256_VERIFY     (key = SPKI DER, iv = signature, data = signing input)

#[cfg(target_arch = "wasm32")]
use crate::asyncify;
use crate::ruby_ffi::{self, Value};
#[cfg(target_arch = "wasm32")]
use crate::unpack_and_free;
use crate::pack_bytes;
use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes128Gcm, Aes256Gcm, KeyInit};
use hmac::{Hmac, Mac};
use md5::Md5;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};
use std::ffi::c_int;

pub const ALG_SHA256: u32 = 1;
pub const ALG_SHA512: u32 = 2;
pub const ALG_HMAC_SHA256: u32 = 3;
pub const ALG_AES_256_GCM_ENC: u32 = 4;
pub const ALG_AES_256_GCM_DEC: u32 = 5;
pub const ALG_PBKDF2_SHA256: u32 = 6;
pub const ALG_RS256_SIGN: u32 = 7;
pub const ALG_RS256_VERIFY: u32 = 8;

pub const MAX_RANDOM_BYTES: usize = 1 << 20;

#[cfg(target_arch = "wasm32")]
extern "C" {
    fn host_crypto_op(
        alg: u32,
        key_ptr: *const u8,
        key_len: usize,
        iv_ptr: *const u8,
        iv_len: usize,
        data_ptr: *const u8,
        data_len: usize,
    ) -> u64;
    fn host_random_bytes(out_ptr: *mut u8, len: usize) -> c_int;
}

static mut OPENSSL_ERR_CLASS: Value = ruby_ffi::QNIL;
static mut CIPHER_ERR_CLASS: Value = ruby_ffi::QNIL;
static mut PKEY_ERR_CLASS: Value = ruby_ffi::QNIL;

fn openssl_error_class() -> Value {
    unsafe {
        if OPENSSL_ERR_CLASS != ruby_ffi::QNIL {
            OPENSSL_ERR_CLASS
        } else {
            ruby_ffi::exception_class("StandardError")
        }
    }
}

fn cipher_error_class() -> Value {
    unsafe {
        if CIPHER_ERR_CLASS != ruby_ffi::QNIL {
            CIPHER_ERR_CLASS
        } else {
            openssl_error_class()
        }
    }
}

fn pkey_error_class() -> Value {
    unsafe {
        if PKEY_ERR_CLASS != ruby_ffi::QNIL {
            PKEY_ERR_CLASS
        } else {
            openssl_error_class()
        }
    }
}

// ---------------------------------------------------------------------------
// Pure-Rust crypto core (shared with host_stubs.rs & native unit tests)
// ---------------------------------------------------------------------------

pub(crate) fn rust_crypto_op(alg: u32, key: &[u8], iv: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    match alg {
        ALG_SHA256 => Some(Sha256::digest(data).to_vec()),
        ALG_SHA512 => Some(Sha512::digest(data).to_vec()),
        ALG_HMAC_SHA256 => {
            let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).ok()?;
            mac.update(data);
            Some(mac.finalize().into_bytes().to_vec())
        }
        ALG_AES_256_GCM_ENC | ALG_AES_256_GCM_DEC => {
            if key.len() != 32 || iv.len() < 2 {
                return None;
            }
            let iv_len = u16::from_le_bytes([iv[0], iv[1]]) as usize;
            if iv.len() < 2 + iv_len {
                return None;
            }
            let nonce_bytes = &iv[2..2 + iv_len];
            if nonce_bytes.len() != 12 {
                return None;
            }
            let aad = &iv[2 + iv_len..];
            let cipher = Aes256Gcm::new_from_slice(key).ok()?;
            let nonce = aes_gcm::Nonce::from_slice(nonce_bytes);
            if alg == ALG_AES_256_GCM_ENC {
                cipher.encrypt(nonce, Payload { msg: data, aad }).ok()
            } else {
                cipher.decrypt(nonce, Payload { msg: data, aad }).ok()
            }
        }
        ALG_PBKDF2_SHA256 => {
            if iv.len() < 8 {
                return None;
            }
            let iterations = u32::from_le_bytes(iv[0..4].try_into().ok()?);
            let dk_len = u32::from_le_bytes(iv[4..8].try_into().ok()?) as usize;
            if iterations == 0 || dk_len > 1024 * 1024 {
                return None;
            }
            let mut out = vec![0u8; dk_len];
            pbkdf2::pbkdf2_hmac::<Sha256>(key, data, iterations, &mut out);
            Some(out)
        }
        _ => None,
    }
}

fn call_host_crypto(alg: u32, key: &[u8], iv: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    #[cfg(target_arch = "wasm32")]
    {
        if asyncify::in_wizer_init() {
            return rust_crypto_op(alg, key, iv, data);
        }
        let packed = unsafe {
            host_crypto_op(
                alg,
                key.as_ptr(),
                key.len(),
                iv.as_ptr(),
                iv.len(),
                data.as_ptr(),
                data.len(),
            )
        };
        return unpack_and_free(packed);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        rust_crypto_op(alg, key, iv, data)
    }
}

pub fn random_bytes(len: usize) -> Result<Vec<u8>, String> {
    if len > MAX_RANDOM_BYTES {
        return Err("random_bytes size out of range".to_string());
    }
    let mut out = vec![0u8; len];
    if len == 0 {
        return Ok(out);
    }
    #[cfg(target_arch = "wasm32")]
    {
        if asyncify::in_wizer_init() {
            // Deterministic PRNG only during Wizer snapshot construction.
            let mut s: u64 = 0x517c_c1b7_2722_0a95;
            for chunk in out.chunks_mut(8) {
                s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut z = s;
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                z ^= z >> 31;
                chunk.copy_from_slice(&z.to_le_bytes()[..chunk.len()]);
            }
            return Ok(out);
        }
        let st = unsafe { host_random_bytes(out.as_mut_ptr(), len) };
        if st != 0 {
            return Err(format!("host_random_bytes failed ({})", st));
        }
        return Ok(out);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        let mut s: u64 = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() ^ (d.subsec_nanos() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
            .unwrap_or(0x853C_49E6_748F_EA9B)
            | 1;
        for chunk in out.chunks_mut(8) {
            s ^= s >> 12;
            s ^= s << 25;
            s ^= s >> 27;
            let v = s.wrapping_mul(0x2545_F491_4F6C_DD1D);
            chunk.copy_from_slice(&v.to_le_bytes()[..chunk.len()]);
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// Digest helpers
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DigestAlg {
    Sha256,
    Sha512,
    Sha1,
    Md5,
}

impl DigestAlg {
    pub fn from_name(name: &str) -> Option<Self> {
        let norm = name
            .trim()
            .to_ascii_uppercase()
            .replace('-', "")
            .replace('_', "");
        match norm.as_str() {
            "SHA256" => Some(Self::Sha256),
            "SHA512" => Some(Self::Sha512),
            "SHA1" => Some(Self::Sha1),
            "MD5" => Some(Self::Md5),
            _ => None,
        }
    }

    pub fn digest_len(self) -> usize {
        match self {
            Self::Sha256 => 32,
            Self::Sha512 => 64,
            Self::Sha1 => 20,
            Self::Md5 => 16,
        }
    }

    pub fn block_len(self) -> usize {
        match self {
            Self::Sha256 | Self::Sha1 | Self::Md5 => 64,
            Self::Sha512 => 128,
        }
    }
}

pub fn digest_bytes(algo_name: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    let alg = DigestAlg::from_name(algo_name)
        .ok_or_else(|| format!("unsupported digest algorithm: {}", algo_name))?;
    match alg {
        DigestAlg::Sha256 => call_host_crypto(ALG_SHA256, &[], &[], data)
            .ok_or_else(|| "SHA256 failed".to_string()),
        DigestAlg::Sha512 => call_host_crypto(ALG_SHA512, &[], &[], data)
            .ok_or_else(|| "SHA512 failed".to_string()),
        DigestAlg::Sha1 => Ok(Sha1::digest(data).to_vec()),
        DigestAlg::Md5 => Ok(Md5::digest(data).to_vec()),
    }
}

pub fn hmac_bytes(algo_name: &str, key: &[u8], data: &[u8]) -> Result<Vec<u8>, String> {
    let alg = DigestAlg::from_name(algo_name)
        .ok_or_else(|| format!("unsupported HMAC digest algorithm: {}", algo_name))?;
    match alg {
        DigestAlg::Sha256 => call_host_crypto(ALG_HMAC_SHA256, key, &[], data)
            .ok_or_else(|| "HMAC-SHA256 failed".to_string()),
        DigestAlg::Sha512 => {
            let mut mac =
                <Hmac<Sha512> as Mac>::new_from_slice(key).map_err(|_| "bad hmac key".to_string())?;
            mac.update(data);
            Ok(mac.finalize().into_bytes().to_vec())
        }
        DigestAlg::Sha1 => {
            let mut mac =
                <Hmac<Sha1> as Mac>::new_from_slice(key).map_err(|_| "bad hmac key".to_string())?;
            mac.update(data);
            Ok(mac.finalize().into_bytes().to_vec())
        }
        DigestAlg::Md5 => {
            let mut mac =
                <Hmac<Md5> as Mac>::new_from_slice(key).map_err(|_| "bad hmac key".to_string())?;
            mac.update(data);
            Ok(mac.finalize().into_bytes().to_vec())
        }
    }
}

pub fn pbkdf2_hmac_bytes(
    pass: &[u8],
    salt: &[u8],
    iterations: u32,
    keylen: usize,
    algo_name: &str,
) -> Result<Vec<u8>, String> {
    let alg = DigestAlg::from_name(algo_name)
        .ok_or_else(|| format!("unsupported PBKDF2 digest: {}", algo_name))?;
    if iterations == 0 {
        return Err("iterations must be positive".to_string());
    }
    match alg {
        DigestAlg::Sha256 => {
            let mut iv = [0u8; 8];
            iv[0..4].copy_from_slice(&iterations.to_le_bytes());
            iv[4..8].copy_from_slice(&(keylen as u32).to_le_bytes());
            call_host_crypto(ALG_PBKDF2_SHA256, pass, &iv, salt)
                .ok_or_else(|| "PBKDF2-SHA256 failed".to_string())
        }
        DigestAlg::Sha1 => {
            let mut out = vec![0u8; keylen];
            pbkdf2::pbkdf2_hmac::<Sha1>(pass, salt, iterations, &mut out);
            Ok(out)
        }
        DigestAlg::Sha512 => {
            let mut out = vec![0u8; keylen];
            pbkdf2::pbkdf2_hmac::<Sha512>(pass, salt, iterations, &mut out);
            Ok(out)
        }
        DigestAlg::Md5 => {
            let mut out = vec![0u8; keylen];
            pbkdf2::pbkdf2_hmac::<Md5>(pass, salt, iterations, &mut out);
            Ok(out)
        }
    }
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

fn resolve_alg_arg(val: Value) -> String {
    if ruby_ffi::is_kind_of(val, ruby_ffi::string_class()) {
        ruby_ffi::string_to_rust_string(val)
    } else if ruby_ffi::is_kind_of(val, ruby_ffi::symbol_class()) {
        ruby_ffi::sym_to_rust_string(val)
    } else {
        let iv = ruby_ffi::iv_get(val, "@alg_name");
        if iv != ruby_ffi::QNIL {
            ruby_ffi::string_to_rust_string(iv)
        } else {
            let name_v = ruby_ffi::funcallv(val, "name", &[]);
            ruby_ffi::string_to_rust_string(name_v)
        }
    }
}

// ---------------------------------------------------------------------------
// AES-GCM & AES-CBC helpers
// ---------------------------------------------------------------------------

pub fn pack_gcm_iv_aad(iv: &[u8], aad: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + iv.len() + aad.len());
    out.extend_from_slice(&(iv.len() as u16).to_le_bytes());
    out.extend_from_slice(iv);
    out.extend_from_slice(aad);
    out
}

pub fn aes_gcm_encrypt(
    key: &[u8],
    iv: &[u8],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<(Vec<u8>, Vec<u8>), String> {
    if iv.len() != 12 {
        return Err("AES-GCM requires a 12-byte IV".to_string());
    }
    let combined = match key.len() {
        32 => {
            let packed_iv = pack_gcm_iv_aad(iv, aad);
            call_host_crypto(ALG_AES_256_GCM_ENC, key, &packed_iv, plaintext)
                .ok_or_else(|| "AES-256-GCM encryption failed".to_string())?
        }
        16 => {
            let cipher = Aes128Gcm::new_from_slice(key).map_err(|_| "invalid key".to_string())?;
            let nonce = aes_gcm::Nonce::from_slice(iv);
            cipher
                .encrypt(nonce, Payload { msg: plaintext, aad })
                .map_err(|_| "AES-128-GCM encryption failed".to_string())?
        }
        _ => return Err("AES-GCM key length must be 16 or 32 bytes".to_string()),
    };
    if combined.len() < 16 {
        return Err("AES-GCM output missing tag".to_string());
    }
    let split = combined.len() - 16;
    Ok((combined[..split].to_vec(), combined[split..].to_vec()))
}

pub fn aes_gcm_decrypt(
    key: &[u8],
    iv: &[u8],
    aad: &[u8],
    ciphertext: &[u8],
    tag: &[u8],
) -> Result<Vec<u8>, String> {
    if iv.len() != 12 || tag.len() != 16 {
        return Err("AES-GCM requires 12-byte IV and 16-byte tag".to_string());
    }
    let mut combined = Vec::with_capacity(ciphertext.len() + tag.len());
    combined.extend_from_slice(ciphertext);
    combined.extend_from_slice(tag);

    match key.len() {
        32 => {
            let packed_iv = pack_gcm_iv_aad(iv, aad);
            call_host_crypto(ALG_AES_256_GCM_DEC, key, &packed_iv, &combined)
                .ok_or_else(|| "OpenSSL::Cipher::CipherError: tag mismatch".to_string())
        }
        16 => {
            let cipher = Aes128Gcm::new_from_slice(key).map_err(|_| "invalid key".to_string())?;
            let nonce = aes_gcm::Nonce::from_slice(iv);
            cipher
                .decrypt(nonce, Payload { msg: &combined, aad })
                .map_err(|_| "OpenSSL::Cipher::CipherError: tag mismatch".to_string())
        }
        _ => Err("AES-GCM key length must be 16 or 32 bytes".to_string()),
    }
}

type Aes256CbcEnc = cbc::Encryptor<aes::Aes256>;
type Aes256CbcDec = cbc::Decryptor<aes::Aes256>;
type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;
type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;

pub fn aes_cbc_encrypt(key: &[u8], iv: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, String> {
    if iv.len() != 16 {
        return Err("AES-CBC requires 16-byte IV".to_string());
    }
    let mut buf = plaintext.to_vec();
    let pad = 16 - (buf.len() % 16);
    buf.resize(buf.len() + pad, pad as u8);
    let len = buf.len();
    match key.len() {
        32 => {
            let enc = Aes256CbcEnc::new_from_slices(key, iv).map_err(|_| "bad key/iv".to_string())?;
            enc.encrypt_padded_mut::<aes::cipher::block_padding::NoPadding>(&mut buf, len)
                .map_err(|_| "cbc encrypt failed".to_string())?;
            Ok(buf)
        }
        16 => {
            let enc = Aes128CbcEnc::new_from_slices(key, iv).map_err(|_| "bad key/iv".to_string())?;
            enc.encrypt_padded_mut::<aes::cipher::block_padding::NoPadding>(&mut buf, len)
                .map_err(|_| "cbc encrypt failed".to_string())?;
            Ok(buf)
        }
        _ => Err("AES-CBC key length must be 16 or 32 bytes".to_string()),
    }
}

pub fn aes_cbc_decrypt(key: &[u8], iv: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    if iv.len() != 16 || ciphertext.is_empty() || ciphertext.len() % 16 != 0 {
        return Err("AES-CBC invalid IV or ciphertext length".to_string());
    }
    let mut buf = ciphertext.to_vec();
    match key.len() {
        32 => {
            let dec = Aes256CbcDec::new_from_slices(key, iv).map_err(|_| "bad key/iv".to_string())?;
            dec.decrypt_padded_mut::<aes::cipher::block_padding::NoPadding>(&mut buf)
                .map_err(|_| "cbc decrypt failed".to_string())?;
        }
        16 => {
            let dec = Aes128CbcDec::new_from_slices(key, iv).map_err(|_| "bad key/iv".to_string())?;
            dec.decrypt_padded_mut::<aes::cipher::block_padding::NoPadding>(&mut buf)
                .map_err(|_| "cbc decrypt failed".to_string())?;
        }
        _ => return Err("AES-CBC key length must be 16 or 32 bytes".to_string()),
    }
    let pad = *buf.last().unwrap_or(&0) as usize;
    if pad == 0 || pad > 16 || pad > buf.len() || !buf[buf.len() - pad..].iter().all(|&b| b as usize == pad) {
        return Err("bad decrypt: invalid PKCS#7 padding".to_string());
    }
    buf.truncate(buf.len() - pad);
    Ok(buf)
}

// ---------------------------------------------------------------------------
// Minimal PEM & ASN.1 DER parsing for RSA PKCS#8 / PKCS#1 / SPKI / X.509 Cert
// ---------------------------------------------------------------------------

fn b64_decode(input: &str) -> Result<Vec<u8>, String> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace() && *b != b'=')
        .collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    let mut i = 0;
    while i < clean.len() {
        let a = val(clean[i]).ok_or_else(|| "invalid base64".to_string())?;
        let b = if i + 1 < clean.len() {
            val(clean[i + 1]).ok_or_else(|| "invalid base64".to_string())?
        } else {
            return Err("truncated base64".to_string());
        };
        out.push((a << 2) | (b >> 4));
        if i + 2 < clean.len() {
            let c = val(clean[i + 2]).ok_or_else(|| "invalid base64".to_string())?;
            out.push((b << 4) | (c >> 2));
            if i + 3 < clean.len() {
                let d = val(clean[i + 3]).ok_or_else(|| "invalid base64".to_string())?;
                out.push((c << 6) | d);
            }
        }
        i += 4;
    }
    Ok(out)
}

fn der_len(buf: &[u8], pos: usize) -> Option<(usize, usize)> {
    let first = *buf.get(pos)?;
    if first < 0x80 {
        Some((first as usize, pos + 1))
    } else {
        let n = (first & 0x7f) as usize;
        if n == 0 || n > 4 || pos + 1 + n > buf.len() {
            return None;
        }
        let mut len = 0usize;
        for &b in &buf[pos + 1..pos + 1 + n] {
            len = (len << 8) | (b as usize);
        }
        Some((len, pos + 1 + n))
    }
}

fn der_tlv(buf: &[u8], pos: usize) -> Option<(u8, usize, usize, usize)> {
    let tag = *buf.get(pos)?;
    let (len, content_start) = der_len(buf, pos + 1)?;
    let end = content_start.checked_add(len)?;
    if end > buf.len() {
        return None;
    }
    Some((tag, content_start, len, end))
}

fn encode_der_tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + content.len());
    out.push(tag);
    let len = content.len();
    if len < 0x80 {
        out.push(len as u8);
    } else if len <= 0xff {
        out.push(0x81);
        out.push(len as u8);
    } else if len <= 0xffff {
        out.push(0x82);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(0x84);
        out.extend_from_slice(&(len as u32).to_be_bytes());
    }
    out.extend_from_slice(content);
    out
}

/// Wrap PKCS#1 `RSAPrivateKey` DER into PKCS#8 `PrivateKeyInfo` DER so WebCrypto
/// `crypto.subtle.importKey("pkcs8", ...)` accepts it directly.
pub fn pkcs1_to_pkcs8(pkcs1: &[u8]) -> Vec<u8> {
    // Version INTEGER 0 + AlgorithmIdentifier (rsaEncryption OID 1.2.840.113549.1.1.1 + NULL) + OCTET STRING
    let version = [0x02u8, 0x01, 0x00];
    let alg_id = [
        0x30u8, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00,
    ];
    let octets = encode_der_tlv(0x04, pkcs1);
    let mut seq_body = Vec::with_capacity(version.len() + alg_id.len() + octets.len());
    seq_body.extend_from_slice(&version);
    seq_body.extend_from_slice(&alg_id);
    seq_body.extend_from_slice(&octets);
    encode_der_tlv(0x30, &seq_body)
}

/// Wrap PKCS#1 `RSAPublicKey` DER into SubjectPublicKeyInfo (SPKI) DER.
pub fn rsa_pub_pkcs1_to_spki(pkcs1_pub: &[u8]) -> Vec<u8> {
    let alg_id = [
        0x30u8, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00,
    ];
    let mut bs = Vec::with_capacity(1 + pkcs1_pub.len());
    bs.push(0x00); // 0 unused bits
    bs.extend_from_slice(pkcs1_pub);
    let bit_string = encode_der_tlv(0x03, &bs);
    let mut seq = Vec::with_capacity(alg_id.len() + bit_string.len());
    seq.extend_from_slice(&alg_id);
    seq.extend_from_slice(&bit_string);
    encode_der_tlv(0x30, &seq)
}

/// Extract SubjectPublicKeyInfo (SPKI) DER from an X.509 Certificate DER.
pub fn extract_spki_from_x509(cert_der: &[u8]) -> Option<Vec<u8>> {
    // Certificate ::= SEQUENCE { tbsCertificate SEQUENCE, ... }
    let (tag, cs, _, _) = der_tlv(cert_der, 0)?;
    if tag != 0x30 {
        return None;
    }
    let (tbs_tag, tbs_cs, _, tbs_end) = der_tlv(cert_der, cs)?;
    if tbs_tag != 0x30 {
        return None;
    }
    let mut p = tbs_cs;
    // Optional [0] EXPLICIT version
    if p < tbs_end && cert_der[p] == 0xa0 {
        let (_, _, _, next) = der_tlv(cert_der, p)?;
        p = next;
    }
    // Skip: serialNumber, signature, issuer, validity, subject (5 TLVs)
    for _ in 0..5 {
        let (_, _, _, next) = der_tlv(cert_der, p)?;
        p = next;
    }
    // Next element is subjectPublicKeyInfo (SEQUENCE)
    let (spki_tag, _, _, spki_end) = der_tlv(cert_der, p)?;
    if spki_tag != 0x30 {
        return None;
    }
    Some(cert_der[p..spki_end].to_vec())
}

#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyKind {
    PrivatePkcs8,
    PublicSpki,
}

pub fn parse_rsa_key(input: &[u8]) -> Result<(Vec<u8>, bool), String> {
    if let Ok(text) = std::str::from_utf8(input) {
        if let Some((label, body)) = extract_pem_block(text) {
            let der = b64_decode(&body)?;
            return match label.as_str() {
                "PRIVATE KEY" => Ok((der, true)),
                "RSA PRIVATE KEY" => Ok((pkcs1_to_pkcs8(&der), true)),
                "PUBLIC KEY" => Ok((der, false)),
                "RSA PUBLIC KEY" => Ok((rsa_pub_pkcs1_to_spki(&der), false)),
                "CERTIFICATE" => {
                    let spki = extract_spki_from_x509(&der)
                        .ok_or_else(|| "failed to extract SPKI from X.509 certificate".to_string())?;
                    Ok((spki, false))
                }
                other => Err(format!("unsupported PEM block: {}", other)),
            };
        }
    }
    // Raw DER heuristics: check if it looks like X.509 cert vs PKCS#8 vs SPKI.
    if let Some(spki) = extract_spki_from_x509(input) {
        // Distinguish cert (starts with SEQUENCE -> SEQUENCE -> [0]/INTEGER) from PKCS#8 (SEQUENCE -> INTEGER)
        if let Some((0x30, cs, _, _)) = der_tlv(input, 0) {
            if let Some((0x30, _, _, _)) = der_tlv(input, cs) {
                return Ok((spki, false));
            }
        }
    }
    // Check if PKCS#8 (SEQUENCE { INTEGER(0), SEQUENCE { OID ... }, OCTET STRING })
    if let Some((0x30, cs, _, _)) = der_tlv(input, 0) {
        if let Some((0x02, _, _, _)) = der_tlv(input, cs) {
            return Ok((input.to_vec(), true));
        }
    }
    Ok((input.to_vec(), false))
}

fn extract_pem_block(text: &str) -> Option<(String, String)> {
    let begin_idx = text.find("-----BEGIN ")?;
    let after_begin = &text[begin_idx + 11..];
    let header_end = after_begin.find("-----")?;
    let label = after_begin[..header_end].trim().to_string();
    let rest = &after_begin[header_end + 5..];
    let footer = format!("-----END {}-----", label);
    let end_idx = rest.find(&footer)?;
    Some((label, rest[..end_idx].to_string()))
}

// ---------------------------------------------------------------------------
// Ruby callbacks: OpenSSL::Digest & Digest::*
// ---------------------------------------------------------------------------

unsafe extern "C" fn rb_digest_class_digest(argc: c_int, argv: *const Value, recv: Value) -> Value {
    let cname = ruby_ffi::string_to_rust_string(ruby_ffi::funcallv(recv, "name", &[]));
    let default_alg = cname.rsplit("::").next().unwrap_or("");
    let (alg_name, data) = if argc == 1 && DigestAlg::from_name(default_alg).is_some() {
        (default_alg.to_string(), ruby_ffi::string_to_bytes(*argv))
    } else if argc == 2 {
        (
            resolve_alg_arg(*argv),
            ruby_ffi::string_to_bytes(*argv.add(1)),
        )
    } else {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Digest.digest expects (data) or (alg, data)",
        );
    };
    match digest_bytes(&alg_name, &data) {
        Ok(b) => ruby_ffi::string_from_bytes(&b),
        Err(msg) => ruby_ffi::raise(openssl_error_class(), &msg),
    }
}

unsafe extern "C" fn rb_digest_class_hexdigest(
    argc: c_int,
    argv: *const Value,
    recv: Value,
) -> Value {
    let cname = ruby_ffi::string_to_rust_string(ruby_ffi::funcallv(recv, "name", &[]));
    let default_alg = cname.rsplit("::").next().unwrap_or("");
    let (alg_name, data) = if argc == 1 && DigestAlg::from_name(default_alg).is_some() {
        (default_alg.to_string(), ruby_ffi::string_to_bytes(*argv))
    } else if argc == 2 {
        (
            resolve_alg_arg(*argv),
            ruby_ffi::string_to_bytes(*argv.add(1)),
        )
    } else {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Digest.hexdigest expects (data) or (alg, data)",
        );
    };
    match digest_bytes(&alg_name, &data) {
        Ok(b) => ruby_ffi::utf8_str_new(&to_hex(&b)),
        Err(msg) => ruby_ffi::raise(openssl_error_class(), &msg),
    }
}

unsafe extern "C" fn rb_digest_init(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    let klass = ruby_ffi::funcallv(self_val, "class", &[]);
    let cname = ruby_ffi::string_to_rust_string(ruby_ffi::funcallv(klass, "name", &[]));
    let default_alg = cname.rsplit("::").next().unwrap_or("");
    let (alg, initial) = if DigestAlg::from_name(default_alg).is_some() && argc <= 1 {
        let data = if argc == 1 {
            ruby_ffi::string_to_bytes(*argv)
        } else {
            Vec::new()
        };
        (default_alg.to_string(), data)
    } else if argc >= 1 {
        let alg = resolve_alg_arg(*argv);
        let data = if argc >= 2 {
            ruby_ffi::string_to_bytes(*argv.add(1))
        } else {
            Vec::new()
        };
        (alg, data)
    } else {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Digest.new expects (name, data=nil)",
        );
    };
    if DigestAlg::from_name(&alg).is_none() {
        ruby_ffi::raise(openssl_error_class(), &format!("Unsupported digest: {}", alg));
    }
    ruby_ffi::iv_set(self_val, "@alg_name", ruby_ffi::utf8_str_new(&alg));
    ruby_ffi::iv_set(self_val, "@buf", ruby_ffi::string_from_bytes(&initial));
    self_val
}

unsafe extern "C" fn rb_digest_update(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "Digest#update expects (data)",
        );
    }
    let mut buf = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@buf"));
    buf.extend_from_slice(&ruby_ffi::string_to_bytes(*argv));
    ruby_ffi::iv_set(self_val, "@buf", ruby_ffi::string_from_bytes(&buf));
    self_val
}

unsafe extern "C" fn rb_digest_reset(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    ruby_ffi::iv_set(self_val, "@buf", ruby_ffi::string_from_bytes(&[]));
    self_val
}

unsafe extern "C" fn rb_digest_inst_digest(
    argc: c_int,
    argv: *const Value,
    self_val: Value,
) -> Value {
    let alg = ruby_ffi::string_to_rust_string(ruby_ffi::iv_get(self_val, "@alg_name"));
    let data = if argc >= 1 && *argv != ruby_ffi::QNIL {
        ruby_ffi::string_to_bytes(*argv)
    } else {
        ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@buf"))
    };
    match digest_bytes(&alg, &data) {
        Ok(b) => ruby_ffi::string_from_bytes(&b),
        Err(msg) => ruby_ffi::raise(openssl_error_class(), &msg),
    }
}

unsafe extern "C" fn rb_digest_inst_hexdigest(
    argc: c_int,
    argv: *const Value,
    self_val: Value,
) -> Value {
    let alg = ruby_ffi::string_to_rust_string(ruby_ffi::iv_get(self_val, "@alg_name"));
    let data = if argc >= 1 && *argv != ruby_ffi::QNIL {
        ruby_ffi::string_to_bytes(*argv)
    } else {
        ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@buf"))
    };
    match digest_bytes(&alg, &data) {
        Ok(b) => ruby_ffi::utf8_str_new(&to_hex(&b)),
        Err(msg) => ruby_ffi::raise(openssl_error_class(), &msg),
    }
}

unsafe extern "C" fn rb_digest_length(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    let alg = ruby_ffi::string_to_rust_string(ruby_ffi::iv_get(self_val, "@alg_name"));
    let len = DigestAlg::from_name(&alg).map(|a| a.digest_len()).unwrap_or(32);
    ruby_ffi::fixnum_from_i64(len as i64)
}

unsafe extern "C" fn rb_digest_block_length(
    _argc: c_int,
    _argv: *const Value,
    self_val: Value,
) -> Value {
    let alg = ruby_ffi::string_to_rust_string(ruby_ffi::iv_get(self_val, "@alg_name"));
    let len = DigestAlg::from_name(&alg).map(|a| a.block_len()).unwrap_or(64);
    ruby_ffi::fixnum_from_i64(len as i64)
}

// ---------------------------------------------------------------------------
// Ruby callbacks: OpenSSL::HMAC
// ---------------------------------------------------------------------------

unsafe extern "C" fn rb_hmac_class_digest(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 3 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "OpenSSL::HMAC.digest expects (digest, key, data)",
        );
    }
    let alg = resolve_alg_arg(*argv);
    let key = ruby_ffi::string_to_bytes(*argv.add(1));
    let data = ruby_ffi::string_to_bytes(*argv.add(2));
    match hmac_bytes(&alg, &key, &data) {
        Ok(b) => ruby_ffi::string_from_bytes(&b),
        Err(msg) => ruby_ffi::raise(openssl_error_class(), &msg),
    }
}

unsafe extern "C" fn rb_hmac_class_hexdigest(
    argc: c_int,
    argv: *const Value,
    _recv: Value,
) -> Value {
    if argc != 3 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "OpenSSL::HMAC.hexdigest expects (digest, key, data)",
        );
    }
    let alg = resolve_alg_arg(*argv);
    let key = ruby_ffi::string_to_bytes(*argv.add(1));
    let data = ruby_ffi::string_to_bytes(*argv.add(2));
    match hmac_bytes(&alg, &key, &data) {
        Ok(b) => ruby_ffi::utf8_str_new(&to_hex(&b)),
        Err(msg) => ruby_ffi::raise(openssl_error_class(), &msg),
    }
}

unsafe extern "C" fn rb_hmac_init(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    if argc != 2 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "OpenSSL::HMAC.new expects (key, digest)",
        );
    }
    let key = ruby_ffi::string_to_bytes(*argv);
    let alg = resolve_alg_arg(*argv.add(1));
    ruby_ffi::iv_set(self_val, "@key", ruby_ffi::string_from_bytes(&key));
    ruby_ffi::iv_set(self_val, "@alg", ruby_ffi::utf8_str_new(&alg));
    ruby_ffi::iv_set(self_val, "@buf", ruby_ffi::string_from_bytes(&[]));
    self_val
}

unsafe extern "C" fn rb_hmac_update(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "HMAC#update expects (data)",
        );
    }
    let mut buf = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@buf"));
    buf.extend_from_slice(&ruby_ffi::string_to_bytes(*argv));
    ruby_ffi::iv_set(self_val, "@buf", ruby_ffi::string_from_bytes(&buf));
    self_val
}

unsafe extern "C" fn rb_hmac_inst_digest(
    _argc: c_int,
    _argv: *const Value,
    self_val: Value,
) -> Value {
    let alg = ruby_ffi::string_to_rust_string(ruby_ffi::iv_get(self_val, "@alg"));
    let key = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@key"));
    let data = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@buf"));
    match hmac_bytes(&alg, &key, &data) {
        Ok(b) => ruby_ffi::string_from_bytes(&b),
        Err(msg) => ruby_ffi::raise(openssl_error_class(), &msg),
    }
}

unsafe extern "C" fn rb_hmac_inst_hexdigest(
    _argc: c_int,
    _argv: *const Value,
    self_val: Value,
) -> Value {
    let alg = ruby_ffi::string_to_rust_string(ruby_ffi::iv_get(self_val, "@alg"));
    let key = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@key"));
    let data = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@buf"));
    match hmac_bytes(&alg, &key, &data) {
        Ok(b) => ruby_ffi::utf8_str_new(&to_hex(&b)),
        Err(msg) => ruby_ffi::raise(openssl_error_class(), &msg),
    }
}

// ---------------------------------------------------------------------------
// Ruby callbacks: OpenSSL::Cipher
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum CipherSpec {
    Aes256Gcm,
    Aes128Gcm,
    Aes256Cbc,
    Aes128Cbc,
}

impl CipherSpec {
    fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "aes-256-gcm" => Some(Self::Aes256Gcm),
            "aes-128-gcm" => Some(Self::Aes128Gcm),
            "aes-256-cbc" => Some(Self::Aes256Cbc),
            "aes-128-cbc" => Some(Self::Aes128Cbc),
            _ => None,
        }
    }

    fn key_len(self) -> usize {
        match self {
            Self::Aes256Gcm | Self::Aes256Cbc => 32,
            Self::Aes128Gcm | Self::Aes128Cbc => 16,
        }
    }

    fn iv_len(self) -> usize {
        match self {
            Self::Aes256Gcm | Self::Aes128Gcm => 12,
            Self::Aes256Cbc | Self::Aes128Cbc => 16,
        }
    }

    fn is_gcm(self) -> bool {
        matches!(self, Self::Aes256Gcm | Self::Aes128Gcm)
    }
}

unsafe extern "C" fn rb_cipher_init(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "OpenSSL::Cipher.new expects (name)",
        );
    }
    let name = ruby_ffi::string_to_rust_string(*argv);
    if CipherSpec::from_name(&name).is_none() {
        ruby_ffi::raise(cipher_error_class(), &format!("unsupported cipher algorithm {}", name));
    }
    ruby_ffi::iv_set(self_val, "@name", ruby_ffi::utf8_str_new(&name));
    ruby_ffi::iv_set(self_val, "@mode", ruby_ffi::utf8_str_new("encrypt"));
    ruby_ffi::iv_set(self_val, "@key", ruby_ffi::string_from_bytes(&[]));
    ruby_ffi::iv_set(self_val, "@iv", ruby_ffi::string_from_bytes(&[]));
    ruby_ffi::iv_set(self_val, "@aad", ruby_ffi::string_from_bytes(&[]));
    ruby_ffi::iv_set(self_val, "@tag", ruby_ffi::string_from_bytes(&[]));
    ruby_ffi::iv_set(self_val, "@buf", ruby_ffi::string_from_bytes(&[]));
    self_val
}

unsafe extern "C" fn rb_cipher_encrypt(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    ruby_ffi::iv_set(self_val, "@mode", ruby_ffi::utf8_str_new("encrypt"));
    ruby_ffi::iv_set(self_val, "@buf", ruby_ffi::string_from_bytes(&[]));
    self_val
}

unsafe extern "C" fn rb_cipher_decrypt(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    ruby_ffi::iv_set(self_val, "@mode", ruby_ffi::utf8_str_new("decrypt"));
    ruby_ffi::iv_set(self_val, "@buf", ruby_ffi::string_from_bytes(&[]));
    self_val
}

unsafe extern "C" fn rb_cipher_reset(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    ruby_ffi::iv_set(self_val, "@buf", ruby_ffi::string_from_bytes(&[]));
    self_val
}

unsafe extern "C" fn rb_cipher_set_key(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "key= expects 1 arg");
    }
    ruby_ffi::iv_set(self_val, "@key", *argv);
    *argv
}

unsafe extern "C" fn rb_cipher_set_iv(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "iv= expects 1 arg");
    }
    ruby_ffi::iv_set(self_val, "@iv", *argv);
    *argv
}

unsafe extern "C" fn rb_cipher_set_aad(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "auth_data= expects 1 arg");
    }
    ruby_ffi::iv_set(self_val, "@aad", *argv);
    *argv
}

unsafe extern "C" fn rb_cipher_get_tag(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    ruby_ffi::iv_get(self_val, "@tag")
}

unsafe extern "C" fn rb_cipher_set_tag(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "auth_tag= expects 1 arg");
    }
    ruby_ffi::iv_set(self_val, "@tag", *argv);
    *argv
}

unsafe extern "C" fn rb_cipher_key_len(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    let name = ruby_ffi::string_to_rust_string(ruby_ffi::iv_get(self_val, "@name"));
    let len = CipherSpec::from_name(&name).map(|s| s.key_len()).unwrap_or(32);
    ruby_ffi::fixnum_from_i64(len as i64)
}

unsafe extern "C" fn rb_cipher_iv_len(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    let name = ruby_ffi::string_to_rust_string(ruby_ffi::iv_get(self_val, "@name"));
    let len = CipherSpec::from_name(&name).map(|s| s.iv_len()).unwrap_or(16);
    ruby_ffi::fixnum_from_i64(len as i64)
}

unsafe extern "C" fn rb_cipher_block_size(_argc: c_int, _argv: *const Value, _self_val: Value) -> Value {
    ruby_ffi::fixnum_from_i64(16)
}

unsafe extern "C" fn rb_cipher_random_key(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    let name = ruby_ffi::string_to_rust_string(ruby_ffi::iv_get(self_val, "@name"));
    let len = CipherSpec::from_name(&name).map(|s| s.key_len()).unwrap_or(32);
    let bytes = random_bytes(len).unwrap_or_else(|e| ruby_ffi::raise(cipher_error_class(), &e));
    let v = ruby_ffi::string_from_bytes(&bytes);
    ruby_ffi::iv_set(self_val, "@key", v);
    v
}

unsafe extern "C" fn rb_cipher_random_iv(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    let name = ruby_ffi::string_to_rust_string(ruby_ffi::iv_get(self_val, "@name"));
    let len = CipherSpec::from_name(&name).map(|s| s.iv_len()).unwrap_or(16);
    let bytes = random_bytes(len).unwrap_or_else(|e| ruby_ffi::raise(cipher_error_class(), &e));
    let v = ruby_ffi::string_from_bytes(&bytes);
    ruby_ffi::iv_set(self_val, "@iv", v);
    v
}

unsafe extern "C" fn rb_cipher_update(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "Cipher#update expects (data)");
    }
    let mut buf = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@buf"));
    buf.extend_from_slice(&ruby_ffi::string_to_bytes(*argv));
    ruby_ffi::iv_set(self_val, "@buf", ruby_ffi::string_from_bytes(&buf));
    // Return empty string during buffered streaming; `#final` emits the full block/AEAD output.
    ruby_ffi::string_from_bytes(&[])
}

unsafe extern "C" fn rb_cipher_final(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    let name = ruby_ffi::string_to_rust_string(ruby_ffi::iv_get(self_val, "@name"));
    let spec = CipherSpec::from_name(&name)
        .unwrap_or_else(|| ruby_ffi::raise(cipher_error_class(), "unknown cipher"));
    let mode = ruby_ffi::string_to_rust_string(ruby_ffi::iv_get(self_val, "@mode"));
    let key = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@key"));
    let iv = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@iv"));
    let aad = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@aad"));
    let tag = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@tag"));
    let buf = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@buf"));

    let out = if spec.is_gcm() {
        if mode == "decrypt" {
            aes_gcm_decrypt(&key, &iv, &aad, &buf, &tag)
                .unwrap_or_else(|e| ruby_ffi::raise(cipher_error_class(), &e))
        } else {
            let (ct, computed_tag) = aes_gcm_encrypt(&key, &iv, &aad, &buf)
                .unwrap_or_else(|e| ruby_ffi::raise(cipher_error_class(), &e));
            ruby_ffi::iv_set(self_val, "@tag", ruby_ffi::string_from_bytes(&computed_tag));
            ct
        }
    } else if mode == "decrypt" {
        aes_cbc_decrypt(&key, &iv, &buf)
            .unwrap_or_else(|e| ruby_ffi::raise(cipher_error_class(), &e))
    } else {
        aes_cbc_encrypt(&key, &iv, &buf)
            .unwrap_or_else(|e| ruby_ffi::raise(cipher_error_class(), &e))
    };

    ruby_ffi::iv_set(self_val, "@buf", ruby_ffi::string_from_bytes(&[]));
    ruby_ffi::string_from_bytes(&out)
}

// ---------------------------------------------------------------------------
// Ruby callbacks: OpenSSL::PKCS5, OpenSSL::PKey::RSA, OpenSSL::Random
// ---------------------------------------------------------------------------

unsafe extern "C" fn rb_pkcs5_pbkdf2_hmac(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 5 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "OpenSSL::PKCS5.pbkdf2_hmac expects (pass, salt, iter, keylen, digest)",
        );
    }
    let pass = ruby_ffi::string_to_bytes(*argv);
    let salt = ruby_ffi::string_to_bytes(*argv.add(1));
    let iter = ruby_ffi::fixnum_arg_checked(argv, 2, 1, 10_000_000)
        .unwrap_or_else(|| ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "invalid iter"))
        as u32;
    let keylen = ruby_ffi::fixnum_arg_checked(argv, 3, 1, 1024 * 1024)
        .unwrap_or_else(|| ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "invalid keylen"))
        as usize;
    let alg = resolve_alg_arg(*argv.add(4));
    match pbkdf2_hmac_bytes(&pass, &salt, iter, keylen, &alg) {
        Ok(b) => ruby_ffi::string_from_bytes(&b),
        Err(msg) => ruby_ffi::raise(openssl_error_class(), &msg),
    }
}

unsafe extern "C" fn rb_pkcs5_pbkdf2_hmac_sha1(
    argc: c_int,
    argv: *const Value,
    _recv: Value,
) -> Value {
    if argc != 4 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "OpenSSL::PKCS5.pbkdf2_hmac_sha1 expects (pass, salt, iter, keylen)",
        );
    }
    let pass = ruby_ffi::string_to_bytes(*argv);
    let salt = ruby_ffi::string_to_bytes(*argv.add(1));
    let iter = ruby_ffi::fixnum_arg_checked(argv, 2, 1, 10_000_000)
        .unwrap_or_else(|| ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "invalid iter"))
        as u32;
    let keylen = ruby_ffi::fixnum_arg_checked(argv, 3, 1, 1024 * 1024)
        .unwrap_or_else(|| ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "invalid keylen"))
        as usize;
    match pbkdf2_hmac_bytes(&pass, &salt, iter, keylen, "SHA1") {
        Ok(b) => ruby_ffi::string_from_bytes(&b),
        Err(msg) => ruby_ffi::raise(openssl_error_class(), &msg),
    }
}

unsafe extern "C" fn rb_rsa_init(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    if argc < 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "OpenSSL::PKey::RSA.new expects (pem_or_der)",
        );
    }
    let raw = ruby_ffi::string_to_bytes(*argv);
    match parse_rsa_key(&raw) {
        Ok((der, is_priv)) => {
            ruby_ffi::iv_set(self_val, "@der", ruby_ffi::string_from_bytes(&der));
            ruby_ffi::iv_set(self_val, "@private", ruby_ffi::bool_to_value(is_priv));
            self_val
        }
        Err(msg) => ruby_ffi::raise(pkey_error_class(), &msg),
    }
}

unsafe extern "C" fn rb_rsa_to_der(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    ruby_ffi::iv_get(self_val, "@der")
}

unsafe extern "C" fn rb_rsa_private_p(_argc: c_int, _argv: *const Value, self_val: Value) -> Value {
    ruby_ffi::iv_get(self_val, "@private")
}

unsafe extern "C" fn rb_rsa_sign(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    if argc != 2 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "RSA#sign expects (digest, data)",
        );
    }
    let alg = resolve_alg_arg(*argv);
    if DigestAlg::from_name(&alg) != Some(DigestAlg::Sha256) {
        ruby_ffi::raise(pkey_error_class(), "Railwork RSA#sign supports SHA256 (RS256)");
    }
    let der = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@der"));
    let data = ruby_ffi::string_to_bytes(*argv.add(1));
    match call_host_crypto(ALG_RS256_SIGN, &der, &[], &data) {
        Some(sig) if !sig.is_empty() => ruby_ffi::string_from_bytes(&sig),
        _ => ruby_ffi::raise(pkey_error_class(), "RS256 sign failed"),
    }
}

unsafe extern "C" fn rb_rsa_verify(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    if argc != 3 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "RSA#verify expects (digest, signature, data)",
        );
    }
    let alg = resolve_alg_arg(*argv);
    if DigestAlg::from_name(&alg) != Some(DigestAlg::Sha256) {
        ruby_ffi::raise(pkey_error_class(), "Railwork RSA#verify supports SHA256 (RS256)");
    }
    let der = ruby_ffi::string_to_bytes(ruby_ffi::iv_get(self_val, "@der"));
    let sig = ruby_ffi::string_to_bytes(*argv.add(1));
    let data = ruby_ffi::string_to_bytes(*argv.add(2));
    match call_host_crypto(ALG_RS256_VERIFY, &der, &sig, &data) {
        Some(res) if res.first() == Some(&1) => ruby_ffi::QTRUE,
        _ => ruby_ffi::QFALSE,
    }
}

unsafe extern "C" fn rb_random_bytes(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "OpenSSL::Random.random_bytes expects (n)",
        );
    }
    let n = ruby_ffi::fixnum_arg_checked(argv, 0, 0, MAX_RANDOM_BYTES as i64)
        .unwrap_or_else(|| ruby_ffi::raise(ruby_ffi::exception_class("ArgumentError"), "size out of range"))
        as usize;
    match random_bytes(n) {
        Ok(b) => ruby_ffi::string_from_bytes(&b),
        Err(msg) => ruby_ffi::raise(openssl_error_class(), &msg),
    }
}

unsafe extern "C" fn rb_secure_compare(argc: c_int, argv: *const Value, _recv: Value) -> Value {
    if argc != 2 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "fixed_length_secure_compare expects (a, b)",
        );
    }
    let a = ruby_ffi::string_to_bytes(*argv);
    let b = ruby_ffi::string_to_bytes(*argv.add(1));
    if a.len() != b.len() {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "inputs must be of equal length",
        );
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    ruby_ffi::bool_to_value(diff == 0)
}

unsafe extern "C" fn rb_x509_cert_init(argc: c_int, argv: *const Value, self_val: Value) -> Value {
    if argc < 1 {
        ruby_ffi::raise(
            ruby_ffi::exception_class("ArgumentError"),
            "OpenSSL::X509::Certificate.new expects (pem_or_der)",
        );
    }
    let raw = ruby_ffi::string_to_bytes(*argv);
    match parse_rsa_key(&raw) {
        Ok((spki, _)) => {
            ruby_ffi::iv_set(self_val, "@spki", ruby_ffi::string_from_bytes(&spki));
            self_val
        }
        Err(msg) => ruby_ffi::raise(openssl_error_class(), &msg),
    }
}

unsafe extern "C" fn rb_x509_cert_public_key(
    _argc: c_int,
    _argv: *const Value,
    self_val: Value,
) -> Value {
    let spki = ruby_ffi::iv_get(self_val, "@spki");
    let openssl = ruby_ffi::const_get(ruby_ffi::object_class(), "OpenSSL");
    let pkey = ruby_ffi::const_get(openssl, "PKey");
    let rsa = ruby_ffi::const_get(pkey, "RSA");
    ruby_ffi::funcallv(rsa, "new", &[spki])
}

/// Register `OpenSSL` and top-level `Digest` modules/classes into CRuby.
pub fn register() {
    let obj = ruby_ffi::object_class();
    let std_err = ruby_ffi::exception_class("StandardError");

    // OpenSSL
    let openssl = ruby_ffi::define_module("OpenSSL");
    let ossl_err = ruby_ffi::define_class_under(openssl, "OpenSSLError", std_err);
    unsafe { OPENSSL_ERR_CLASS = ossl_err };
    std::mem::forget(ruby_ffi::GcPinned::new(openssl));
    std::mem::forget(ruby_ffi::GcPinned::new(ossl_err));

    ruby_ffi::define_module_function(openssl, "fixed_length_secure_compare", rb_secure_compare);

    // OpenSSL::Digest + subclasses
    let digest_cls = ruby_ffi::define_class_under(openssl, "Digest", obj);
    ruby_ffi::define_singleton_method(digest_cls, "digest", rb_digest_class_digest);
    ruby_ffi::define_singleton_method(digest_cls, "hexdigest", rb_digest_class_hexdigest);
    ruby_ffi::define_method(digest_cls, "initialize", rb_digest_init);
    ruby_ffi::define_method(digest_cls, "update", rb_digest_update);
    ruby_ffi::define_method(digest_cls, "<<", rb_digest_update);
    ruby_ffi::define_method(digest_cls, "reset", rb_digest_reset);
    ruby_ffi::define_method(digest_cls, "digest", rb_digest_inst_digest);
    ruby_ffi::define_method(digest_cls, "hexdigest", rb_digest_inst_hexdigest);
    ruby_ffi::define_method(digest_cls, "digest_length", rb_digest_length);
    ruby_ffi::define_method(digest_cls, "block_length", rb_digest_block_length);
    for sub in ["SHA256", "SHA512", "SHA1", "MD5"] {
        let _ = ruby_ffi::define_class_under(digest_cls, sub, digest_cls);
    }

    // Top-level Digest::*
    let top_digest = ruby_ffi::define_module("Digest");
    let top_digest_base = ruby_ffi::define_class_under(top_digest, "Base", digest_cls);
    for sub in ["SHA256", "SHA512", "SHA1", "MD5"] {
        let _ = ruby_ffi::define_class_under(top_digest, sub, top_digest_base);
    }

    // OpenSSL::HMAC
    let hmac_cls = ruby_ffi::define_class_under(openssl, "HMAC", obj);
    ruby_ffi::define_singleton_method(hmac_cls, "digest", rb_hmac_class_digest);
    ruby_ffi::define_singleton_method(hmac_cls, "hexdigest", rb_hmac_class_hexdigest);
    ruby_ffi::define_method(hmac_cls, "initialize", rb_hmac_init);
    ruby_ffi::define_method(hmac_cls, "update", rb_hmac_update);
    ruby_ffi::define_method(hmac_cls, "<<", rb_hmac_update);
    ruby_ffi::define_method(hmac_cls, "digest", rb_hmac_inst_digest);
    ruby_ffi::define_method(hmac_cls, "hexdigest", rb_hmac_inst_hexdigest);

    // OpenSSL::Cipher
    let cipher_cls = ruby_ffi::define_class_under(openssl, "Cipher", obj);
    let cipher_err = ruby_ffi::define_class_under(cipher_cls, "CipherError", ossl_err);
    unsafe { CIPHER_ERR_CLASS = cipher_err };
    std::mem::forget(ruby_ffi::GcPinned::new(cipher_err));
    ruby_ffi::define_method(cipher_cls, "initialize", rb_cipher_init);
    ruby_ffi::define_method(cipher_cls, "encrypt", rb_cipher_encrypt);
    ruby_ffi::define_method(cipher_cls, "decrypt", rb_cipher_decrypt);
    ruby_ffi::define_method(cipher_cls, "reset", rb_cipher_reset);
    ruby_ffi::define_method(cipher_cls, "key=", rb_cipher_set_key);
    ruby_ffi::define_method(cipher_cls, "iv=", rb_cipher_set_iv);
    ruby_ffi::define_method(cipher_cls, "auth_data=", rb_cipher_set_aad);
    ruby_ffi::define_method(cipher_cls, "auth_tag", rb_cipher_get_tag);
    ruby_ffi::define_method(cipher_cls, "auth_tag=", rb_cipher_set_tag);
    ruby_ffi::define_method(cipher_cls, "key_len", rb_cipher_key_len);
    ruby_ffi::define_method(cipher_cls, "iv_len", rb_cipher_iv_len);
    ruby_ffi::define_method(cipher_cls, "block_size", rb_cipher_block_size);
    ruby_ffi::define_method(cipher_cls, "random_key", rb_cipher_random_key);
    ruby_ffi::define_method(cipher_cls, "random_iv", rb_cipher_random_iv);
    ruby_ffi::define_method(cipher_cls, "update", rb_cipher_update);
    ruby_ffi::define_method(cipher_cls, "final", rb_cipher_final);

    // OpenSSL::PKCS5
    let pkcs5_mod = ruby_ffi::define_module_under(openssl, "PKCS5");
    ruby_ffi::define_module_function(pkcs5_mod, "pbkdf2_hmac", rb_pkcs5_pbkdf2_hmac);
    ruby_ffi::define_module_function(pkcs5_mod, "pbkdf2_hmac_sha1", rb_pkcs5_pbkdf2_hmac_sha1);

    // OpenSSL::PKey::RSA & OpenSSL::X509::Certificate
    let pkey_mod = ruby_ffi::define_module_under(openssl, "PKey");
    let pkey_err = ruby_ffi::define_class_under(pkey_mod, "PKeyError", ossl_err);
    unsafe { PKEY_ERR_CLASS = pkey_err };
    std::mem::forget(ruby_ffi::GcPinned::new(pkey_err));
    let rsa_cls = ruby_ffi::define_class_under(pkey_mod, "RSA", obj);
    ruby_ffi::define_method(rsa_cls, "initialize", rb_rsa_init);
    ruby_ffi::define_method(rsa_cls, "to_der", rb_rsa_to_der);
    ruby_ffi::define_method(rsa_cls, "private?", rb_rsa_private_p);
    ruby_ffi::define_method(rsa_cls, "sign", rb_rsa_sign);
    ruby_ffi::define_method(rsa_cls, "verify", rb_rsa_verify);

    let x509_mod = ruby_ffi::define_module_under(openssl, "X509");
    let cert_cls = ruby_ffi::define_class_under(x509_mod, "Certificate", obj);
    ruby_ffi::define_method(cert_cls, "initialize", rb_x509_cert_init);
    ruby_ffi::define_method(cert_cls, "public_key", rb_x509_cert_public_key);

    // OpenSSL::Random
    let random_mod = ruby_ffi::define_module_under(openssl, "Random");
    ruby_ffi::define_module_function(random_mod, "random_bytes", rb_random_bytes);

    for feat in [
        "openssl",
        "openssl.rb",
        "openssl.so",
        "digest",
        "digest.rb",
        "digest/sha2",
        "digest/sha2.rb",
        "digest/sha1",
        "digest/sha1.rb",
        "digest/md5",
        "digest/md5.rb",
    ] {
        ruby_ffi::provide(feat);
    }

    let _ = pack_bytes as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_and_sha512_vectors() {
        let d256 = digest_bytes("SHA256", b"abc").unwrap();
        assert_eq!(
            to_hex(&d256),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let d512 = digest_bytes("SHA512", b"abc").unwrap();
        assert_eq!(d512.len(), 64);
        assert!(to_hex(&d512).starts_with("ddaf35a193617abacc417349ae204131"));
    }

    #[test]
    fn hmac_sha256_rfc4231_vector1() {
        let key = [0x0bu8; 20];
        let mac = hmac_bytes("SHA256", &key, b"Hi There").unwrap();
        assert_eq!(
            to_hex(&mac),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
    }

    #[test]
    fn aes_256_gcm_round_trip_and_aad_check() {
        let key = [0x42u8; 32];
        let iv = [0x11u8; 12];
        let aad = b"railwork-header";
        let pt = b"secret session cookie payload";

        let (ct, tag) = aes_gcm_encrypt(&key, &iv, aad, pt).unwrap();
        let dec = aes_gcm_decrypt(&key, &iv, aad, &ct, &tag).unwrap();
        assert_eq!(dec, pt);

        // Wrong AAD must fail authentication.
        assert!(aes_gcm_decrypt(&key, &iv, b"tampered", &ct, &tag).is_err());
    }

    #[test]
    fn aes_256_cbc_round_trip() {
        let key = [0x24u8; 32];
        let iv = [0x99u8; 16];
        let pt = b"hello rails cbc";
        let ct = aes_cbc_encrypt(&key, &iv, pt).unwrap();
        assert_eq!(aes_cbc_decrypt(&key, &iv, &ct).unwrap(), pt);
    }

    #[test]
    fn pbkdf2_sha256_vector() {
        let dk = pbkdf2_hmac_bytes(b"password", b"salt", 1, 32, "SHA256").unwrap();
        assert_eq!(
            to_hex(&dk),
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"
        );
    }

    #[test]
    fn pkcs1_wraps_into_pkcs8_and_x509_extracts_spki() {
        let fake_pkcs1 = [0x30u8, 0x03, 0x02, 0x01, 0x00];
        let pkcs8 = pkcs1_to_pkcs8(&fake_pkcs1);
        assert_eq!(pkcs8[0], 0x30);
        let (_, is_priv) = parse_rsa_key(&pkcs8).unwrap();
        assert!(is_priv);

        // Minimal synthetic X.509 certificate:
        // SEQUENCE { tbsCertificate SEQUENCE { serial INTEGER 1, sig SEQ{}, issuer SEQ{}, validity SEQ{}, subject SEQ{}, spki SEQUENCE { NULL } }, sigAlg SEQ{}, sig BITSTRING{} }
        let null_seq = encode_der_tlv(0x30, &[0x05, 0x00]);
        let int_one = [0x02u8, 0x01, 0x01];
        let spki = encode_der_tlv(0x30, &[0x30, 0x02, 0x05, 0x00]);
        let mut tbs = Vec::new();
        tbs.extend_from_slice(&int_one);
        for _ in 0..4 {
            tbs.extend_from_slice(&null_seq);
        }
        tbs.extend_from_slice(&spki);
        let tbs_tlv = encode_der_tlv(0x30, &tbs);
        let mut cert_body = Vec::new();
        cert_body.extend_from_slice(&tbs_tlv);
        cert_body.extend_from_slice(&null_seq);
        let cert = encode_der_tlv(0x30, &cert_body);
        assert_eq!(extract_spki_from_x509(&cert).unwrap(), spki);
    }
}
