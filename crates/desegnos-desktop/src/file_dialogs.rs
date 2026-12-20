
#[cfg(all(target_os = "linux", feature = "portal-dialogs"))]
pub fn picked<T>(picked: Option<T>) -> Result<Option<T>, String> {
    if picked.is_none() && !crate::portal::available() {
        return Err(crate::portal::MESSAGE.to_owned());
    }
    Ok(picked)
}

#[cfg(not(all(target_os = "linux", feature = "portal-dialogs")))]
pub fn picked<T>(picked: Option<T>) -> Result<Option<T>, String> {
    Ok(picked)
}

pub fn note_missing_portal() {
    #[cfg(all(target_os = "linux", feature = "portal-dialogs"))]
    if !crate::portal::available() {
        eprintln!("{}", crate::portal::MESSAGE);
    }
}
