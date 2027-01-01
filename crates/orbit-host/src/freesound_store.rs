use super::LoginError;

#[cfg(windows)]
mod platform {
    use super::LoginError;
    use windows::{
        core::{PCWSTR, PWSTR},
        Win32::{
            Foundation::ERROR_NOT_FOUND,
            Security::Credentials::{
                CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW,
                CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
            },
        },
    };

    pub fn read(target: &str) -> Result<Option<Vec<u8>>, LoginError> {
        let target: Vec<_> = target.encode_utf16().chain([0]).collect();
        let mut ptr = std::ptr::null_mut();
        // CredReadW owns the returned buffer until CredFree. Copy only the opaque token.
        unsafe {
            if let Err(error) =
                CredReadW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None, &mut ptr)
            {
                return if error.code() == ERROR_NOT_FOUND.to_hresult() {
                    Ok(None)
                } else {
                    Err(LoginError::Storage)
                };
            }
            let credential = ptr.as_ref().ok_or(LoginError::Storage)?;
            let bytes = if credential.CredentialBlob.is_null()
                || credential.CredentialBlobSize > CRED_MAX_CREDENTIAL_BLOB_SIZE
            {
                Err(LoginError::Storage)
            } else {
                Ok(Some(
                    std::slice::from_raw_parts(
                        credential.CredentialBlob,
                        credential.CredentialBlobSize as usize,
                    )
                    .to_vec(),
                ))
            };
            CredFree(ptr.cast());
            bytes
        }
    }

    pub fn save(target: &str, token: &[u8]) -> Result<(), LoginError> {
        if token.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
            return Err(LoginError::Storage);
        }
        let mut target: Vec<_> = target.encode_utf16().chain([0]).collect();
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_mut_ptr()),
            CredentialBlobSize: token.len() as u32,
            CredentialBlob: token.as_ptr().cast_mut(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // Both buffers outlive this synchronous call.
        unsafe { CredWriteW(&credential, 0) }.map_err(|_| LoginError::Storage)
    }

    pub fn delete(target: &str) -> Result<(), LoginError> {
        let target: Vec<_> = target.encode_utf16().chain([0]).collect();
        match unsafe { CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None) } {
            Ok(()) => Ok(()),
            Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => Ok(()),
            Err(_) => Err(LoginError::Storage),
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::LoginError;
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    const NOT_FOUND: i32 = -25300; // errSecItemNotFound

    pub fn read(target: &str) -> Result<Option<Vec<u8>>, LoginError> {
        match get_generic_password(target, "Freesound") {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.code() == NOT_FOUND => Ok(None),
            Err(_) => Err(LoginError::Storage),
        }
    }

    pub fn save(target: &str, token: &[u8]) -> Result<(), LoginError> {
        set_generic_password(target, "Freesound", token).map_err(|_| LoginError::Storage)
    }

    pub fn delete(target: &str) -> Result<(), LoginError> {
        match delete_generic_password(target, "Freesound") {
            Ok(()) => Ok(()),
            Err(error) if error.code() == NOT_FOUND => Ok(()),
            Err(_) => Err(LoginError::Storage),
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::LoginError;
    use oo7::Keyring;

    async fn unlocked() -> oo7::Result<Keyring> {
        let ring = Keyring::new().await?;
        ring.unlock().await?;
        Ok(ring)
    }

    pub fn read(target: &str) -> Result<Option<Vec<u8>>, LoginError> {
        pollster::block_on(async {
            let entries = unlocked()
                .await
                .map_err(|_| LoginError::Storage)?
                .search_items(&[("service", target)])
                .await
                .map_err(|_| LoginError::Storage)?;
            match entries.as_slice() {
                [] => Ok(None),
                [entry] => {
                    entry.unlock().await.map_err(|_| LoginError::Storage)?;
                    Ok(Some(
                        entry
                            .secret()
                            .await
                            .map_err(|_| LoginError::Storage)?
                            .to_vec(),
                    ))
                }
                _ => Err(LoginError::Storage),
            }
        })
    }

    pub fn save(target: &str, token: &[u8]) -> Result<(), LoginError> {
        pollster::block_on(async {
            unlocked()
                .await?
                .create_item(
                    "Presenter Orbit – Freesound",
                    &[("service", target)],
                    token,
                    true,
                )
                .await
        })
        .map_err(|_| LoginError::Storage)
    }

    pub fn delete(target: &str) -> Result<(), LoginError> {
        pollster::block_on(async { unlocked().await?.delete(&[("service", target)]).await })
            .map_err(|_| LoginError::Storage)
    }
}

pub(super) use platform::{delete, read, save};
