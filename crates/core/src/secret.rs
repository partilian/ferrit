//! Passwords are kept by the operating system: Credential Manager on Windows.

use anyhow::{Context, Result};
use keyring::{Entry, Error};

fn entry(name: &str) -> Result<Entry> {
    Entry::new("Ferrit", name).context("the password store is not available")
}

pub fn save(name: &str, password: &str) -> Result<()> {
    entry(name)?.set_password(password).context("cannot save the password")
}

pub fn load(name: &str) -> Result<Option<String>> {
    match entry(name)?.get_password() {
        Ok(password) => Ok(Some(password)),
        Err(Error::NoEntry) => Ok(None),
        Err(error) => Err(error).context("cannot read the saved password"),
    }
}

pub fn forget(name: &str) -> Result<()> {
    match entry(name)?.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(error) => Err(error).context("cannot delete the saved password"),
    }
}
