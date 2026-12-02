//! Structured kernel logging.
//!
//! guide.md §Logging & Debug: a kernel `log` facade, no `println!`
//! outside debug builds, and every failed resource operation logs *what*
//! failed and the resource's trust level at the time — the accountability
//! principle in code.

use crate::Output;
use core::fmt::{self, Write};
use resource_core::{KernelError, ResourceId, TrustLevel};

/// Log severity.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Info,
    Warn,
    Error,
}

impl Level {
    fn as_str(self) -> &'static str {
        match self {
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
        }
    }
}

/// Fixed-size line buffer so structured events format without alloc.
pub(crate) struct LineBuf {
    buf: [u8; 192],
    len: usize,
}

impl LineBuf {
    pub(crate) fn new() -> Self {
        Self {
            buf: [0; 192],
            len: 0,
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        // SAFETY-FREE: we only ever write valid UTF-8 (all inputs are
        // &str or ASCII formatting), so the filled prefix is valid UTF-8.
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl fmt::Write for LineBuf {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let room = self.buf.len() - self.len;
        let take = s.len().min(room);
        self.buf[self.len..self.len + take].copy_from_slice(&s.as_bytes()[..take]);
        self.len += take;
        Ok(())
    }
}

/// The kernel log facade — owns the output sink.
pub struct Logger<'a> {
    out: &'a mut dyn Output,
}

impl<'a> Logger<'a> {
    pub fn new(out: &'a mut dyn Output) -> Self {
        Self { out }
    }

    /// Plain message line: `LEVEL message`.
    pub fn line(&mut self, level: Level, msg: &str) {
        let mut b = LineBuf::new();
        let _ = write!(b, "{} {}", level.as_str(), msg);
        self.out.write_str(b.as_str());
        self.out.write_str("\r\n");
    }

    /// Formatted message line — for callers that need numbers or
    /// composed values in a message (`log!(kernel, Level::Info, ...)`
    /// style via `format_args!`).
    pub fn line_fmt(&mut self, level: Level, args: fmt::Arguments<'_>) {
        let mut b = LineBuf::new();
        let _ = write!(b, "{} ", level.as_str());
        let _ = b.write_fmt(args);
        self.out.write_str(b.as_str());
        self.out.write_str("\r\n");
    }

    /// Structured event line for resource operations:
    /// `LEVEL resource=0x… trust=… op=… detail`.
    ///
    /// `trust` is `None` when the resource id is unknown — logged as
    /// `unknown`, which is itself diagnostic information.
    pub fn event(
        &mut self,
        level: Level,
        resource: ResourceId,
        trust: Option<TrustLevel>,
        op: &str,
        detail: &str,
    ) {
        let mut b = LineBuf::new();
        let _ = write!(
            b,
            "{} resource=0x{:08x} trust={} op={} {}",
            level.as_str(),
            resource.0,
            trust_str(trust),
            op,
            detail
        );
        self.out.write_str(b.as_str());
        self.out.write_str("\r\n");
    }
}

/// Trust level as a log token; `None` → `unknown`.
pub fn trust_str(trust: Option<TrustLevel>) -> &'static str {
    match trust {
        Some(TrustLevel::Trusted) => "trusted",
        Some(TrustLevel::Nominal) => "nominal",
        Some(TrustLevel::Degraded) => "degraded",
        Some(TrustLevel::Untrusted) => "untrusted",
        None => "unknown",
    }
}

/// KernelError as a stable log token (not Debug — log vocabulary should
/// not churn with enum layout).
pub fn error_str(err: KernelError) -> &'static str {
    match err {
        KernelError::UnknownResource => "unknown_resource",
        KernelError::RegistryFull => "registry_full",
        KernelError::PermissionDenied => "permission_denied",
        KernelError::BadPresence => "bad_presence",
        KernelError::UnknownGrantParty => "unknown_grant_party",
        KernelError::GrantMissing => "grant_missing",
    }
}
