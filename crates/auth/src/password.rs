//! Use an anonymous mapping for Argon2 scratch space so each request releases its pages.
use argon2::{
    Algorithm, Argon2, Block, Params, PasswordHash, PasswordHasher, Version,
    password_hash::{Decimal, Error, Ident, Output, Result, Salt},
};
use memmap2::MmapMut;

pub(super) struct MappedArgon2;

impl PasswordHasher for MappedArgon2 {
    type Params = Params;

    fn hash_password_customized<'a>(
        &self,
        password: &[u8],
        algorithm: Option<Ident<'a>>,
        version: Option<Decimal>,
        params: Params,
        salt: impl Into<Salt<'a>>,
    ) -> Result<PasswordHash<'a>> {
        let algorithm = algorithm
            .map(Algorithm::try_from)
            .transpose()?
            .unwrap_or_default();
        let version = version
            .map(Version::try_from)
            .transpose()?
            .unwrap_or_default();
        let salt = salt.into();
        let mut salt_buf = [0; 64];
        let salt_bytes = salt.decode_b64(&mut salt_buf)?;
        let output_len = params.output_len().unwrap_or(Params::DEFAULT_OUTPUT_LEN);
        let phc_params = (&params).try_into()?;
        let count = params.block_count();
        let argon = Argon2::new(algorithm, version, params);
        let hash = Output::init_with(output_len, |out| {
            let bytes = count.checked_mul(size_of::<Block>()).ok_or(Error::Crypto)?;
            let mut memory = MmapMut::map_anon(bytes).map_err(|_| Error::Crypto)?;
            // Anonymous pages are zero-initialized. An Argon2 Block is an aligned
            // array of u64 words, for which every initialized bit pattern is valid.
            let (prefix, blocks, suffix) = unsafe { memory.align_to_mut::<Block>() };
            if !prefix.is_empty() || !suffix.is_empty() || blocks.len() != count {
                return Err(Error::Crypto);
            }
            Ok(argon.hash_password_into_with_memory(password, salt_bytes, out, blocks)?)
        })?;
        Ok(PasswordHash {
            algorithm: algorithm.ident(),
            version: Some(version.into()),
            params: phc_params,
            salt: Some(salt),
            hash: Some(hash),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use argon2::password_hash::SaltString;
    #[test]
    fn scratch_allocation_preserves_existing_verifiers_and_parameters() {
        let salt = SaltString::encode_b64(b"fixed test salt").unwrap();
        for (algorithm, version, params) in [
            (Algorithm::Argon2id, Version::V0x13, Params::default()),
            (
                Algorithm::Argon2i,
                Version::V0x10,
                Params::new(64, 2, 2, Some(24)).unwrap(),
            ),
        ] {
            let reference = Argon2::new(algorithm, version, params.clone())
                .hash_password(b"example", &salt)
                .unwrap()
                .to_string();
            let mapped = MappedArgon2
                .hash_password_customized(
                    b"example",
                    Some(algorithm.ident()),
                    Some(version.into()),
                    params,
                    &salt,
                )
                .unwrap();
            assert_eq!(mapped.to_string(), reference);
            assert!(crate::verify("example", &reference));
            assert!(!crate::verify("different", &reference));
        }
        assert!(!crate::verify("example", "not-a-verifier"));
    }
}
