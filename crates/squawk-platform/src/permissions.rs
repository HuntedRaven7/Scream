//! Platform permission checks and first-run explainers.

use serde::{Deserialize, Serialize};

/// Kinds of OS permission Squawk may require.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    /// Microphone capture.
    Microphone,
    /// Global hotkey / Input Monitoring (macOS).
    InputMonitoring,
    /// Accessibility API for text insertion (macOS/Windows).
    Accessibility,
}

/// Observed permission state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionState {
    /// Granted.
    Granted,
    /// Not yet decided.
    Unknown,
    /// Explicitly denied; user must change OS settings.
    Denied,
}

/// User-facing explainer for a permission.
#[derive(Debug, Clone, Copy)]
pub struct PermissionExplainer {
    /// Permission kind.
    pub permission: Permission,
    /// Short title for the first-run wizard.
    pub title: &'static str,
    /// Plain-language reason.
    pub description: &'static str,
    /// OS settings hint.
    pub settings_hint: &'static str,
}

/// Explainers used by the first-run wizard (#37).
pub const EXPLAINERS: &[PermissionExplainer] = &[
    PermissionExplainer {
        permission: Permission::Microphone,
        title: "Microphone access",
        description: "Squawk needs your microphone to transcribe speech. Audio never leaves this computer.",
        settings_hint: "Linux: check your compositor's audio permission settings. macOS: System Settings > Privacy & Security > Microphone. Windows: Settings > Privacy & security > Microphone.",
    },
    PermissionExplainer {
        permission: Permission::InputMonitoring,
        title: "Global shortcut / Input Monitoring",
        description: "Lets Squawk receive your chosen dictation hotkey while another app is focused.",
        settings_hint: "Wayland: bind `squawk --toggle` in your compositor. macOS: System Settings > Privacy & Security > Input Monitoring.",
    },
    PermissionExplainer {
        permission: Permission::Accessibility,
        title: "Text insertion",
        description: "Lets Squawk paste or type transcribed text into the focused application.",
        settings_hint: "macOS: System Settings > Privacy & Security > Accessibility.",
    },
];

/// Platform permission provider.
pub trait Permissions: Send {
    /// Query `permission`.
    fn status(&self, permission: Permission) -> PermissionState;
}

/// Conservative fake used on Linux headless and in tests.
#[derive(Debug, Default)]
pub struct UnknownPermissions;

impl Permissions for UnknownPermissions {
    fn status(&self, _permission: Permission) -> PermissionState {
        PermissionState::Unknown
    }
}
