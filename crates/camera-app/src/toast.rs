//! Lightweight toast notifications shown by the UI.

use std::time::{Duration, Instant};

/// Visual category of a toast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Info,
    Warning,
    Error,
}

impl ToastKind {
    /// Default lifetime: 4 s, errors stay 6 s.
    pub fn default_duration(self) -> Duration {
        match self {
            ToastKind::Error => Duration::from_secs(6),
            ToastKind::Success | ToastKind::Info | ToastKind::Warning => Duration::from_secs(4),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ToastKind::Success => "成功",
            ToastKind::Info => "提示",
            ToastKind::Warning => "注意",
            ToastKind::Error => "错误",
        }
    }
}

/// One notification. Expiry is handled by the controller's `poll`.
#[derive(Debug, Clone)]
pub struct Toast {
    pub id: u64,
    pub kind: ToastKind,
    pub message: String,
    pub created_at: Instant,
    pub expires_at: Instant,
    pub duration: Duration,
}

impl Toast {
    pub fn remaining(&self, now: Instant) -> Duration {
        self.expires_at.saturating_duration_since(now)
    }

    /// 1.0 right after creation, 0.0 at expiry (used for fade-out).
    pub fn remaining_fraction(&self, now: Instant) -> f32 {
        if self.duration.is_zero() {
            return 0.0;
        }
        (self.remaining(now).as_secs_f32() / self.duration.as_secs_f32()).clamp(0.0, 1.0)
    }
}
