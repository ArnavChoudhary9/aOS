//! What a system call returns in RAX.

/// Declares [`Error`] together with the list of its values.
macro_rules! errors {
    ($($(#[$meta:meta])* $variant:ident = $value:literal,)*) => {
        /// The result of a system call. [`Error::Ok`] is success. New values
        /// go at the end.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u64)]
        pub enum Error {
            $($(#[$meta])* $variant = $value,)*
        }

        impl Error {
            pub const ALL: &'static [Error] = &[$(Error::$variant,)*];

            /// `None` for a value this version doesn't define.
            pub const fn from_raw(raw: u64) -> Option<Error> {
                match raw {
                    $($value => Some(Error::$variant),)*
                    _ => None,
                }
            }
        }
    };
}

errors! {
    Ok = 0,
    /// The slot is empty or out of range.
    InvalidCap = 1,
    /// The capability is for a different type of object.
    WrongType = 2,
    /// The capability lacks a right the call needs.
    NoRights = 3,
    /// An argument is wrong, or there is no such system call.
    BadArg = 4,
    /// The caller named memory it can't access (Unix `EFAULT`).
    Fault = 5,
    /// The kernel is out of memory or object slots.
    NoMemory = 6,
    /// The caller has used up its allowance.
    QuotaExceeded = 7,
    /// It would have to wait, and the caller asked not to.
    WouldBlock = 8,
    /// The deadline passed.
    Timeout = 9,
    /// The server received the call but died without replying.
    ServerDied = 10,
    /// Nothing will ever answer: the service is gone for good.
    ServiceLost = 11,
    /// The endpoint is closed.
    Closed = 12,
    /// Something is already mapped there.
    AlreadyMapped = 13,
    /// A blocking call was cut short.
    Interrupted = 14,
}

impl Error {
    /// RAX as a `Result`.
    ///
    /// A value this version doesn't define becomes [`Error::BadArg`]: it can
    /// only come from a newer kernel breaking the rule in the crate docs.
    pub const fn result(raw: u64) -> Result<(), Error> {
        match Error::from_raw(raw) {
            Some(Error::Ok) => Result::Ok(()),
            Some(error) => Err(error),
            None => Err(Error::BadArg),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip_and_are_dense() {
        for (number, &error) in Error::ALL.iter().enumerate() {
            assert_eq!(error as u64, number as u64);
            assert_eq!(Error::from_raw(number as u64), Some(error));
        }
        assert_eq!(Error::from_raw(Error::ALL.len() as u64), None);
        assert_eq!(Error::from_raw(u64::MAX), None);
    }

    #[test]
    fn results() {
        assert_eq!(Error::result(0), Result::Ok(()));
        for &error in &Error::ALL[1..] {
            assert_eq!(Error::result(error as u64), Err(error));
        }
        assert_eq!(Error::result(999), Err(Error::BadArg));
    }
}
