//! The two privacy records a settings host reaches in this crate (agent-settings design,
//! "Hosts" and "Stores and appliers"; agent settings S3, Part B).
//!
//! Each record is written by its one owner, behind the configuration routes' chain, exactly as
//! the person's own request is:
//!
//! * the master privacy switch (`privacy.tiers`): [`config_write_refusal`] for the switch's
//!   key, then [`crate::privacy::master_switch::apply`], which raises the computer's sign-in to
//!   turn protection off, writes the record with its stamp and moves the live switch;
//! * the cross-institution mixing policy (`privacy.mixing`): [`config_write_refusal`] for the
//!   policy's key, then [`crate::privacy::mixing::apply`], which asks the person's proof in
//!   both directions and the computer's sign-in to loosen.
//!
//! The standing each owner reads is [`WriteStanding::from_settings`]: a chat's own request
//! carries no proof, so every gate that asks for the person refuses it with the sentence the
//! door gives a caller holding only the daemon secret, and an approved card carries the proof
//! the person's own request from the app carries.
//!
//! The usage limits, the dictionary and the dictation history are records too; their owners
//! live in the server, which registers their stores (`routes::settings_tools::records`).

use async_trait::async_trait;
use serde_json::Value;

use super::host::RecordStore;
use super::registry::Entry;
use super::standing::Standing;
use super::write_gate::{config_write_refusal, ConfigChange, WriteStanding};
use crate::config::Config;
use crate::privacy::mixing::{self, MIXING_POLICY_CONFIG_KEY};
use crate::privacy::{PRIVACY_TIERS_CONFIG_KEY, PRIVACY_TIERS_DISABLE_PHRASE};

/// The registry's name for the master privacy switch's record.
pub const PRIVACY_MASTER_SWITCH: &str = "privacy_master_switch";
/// The registry's name for the mixing policy's record.
pub const PRIVACY_MIXING: &str = "privacy_mixing";

/// The master privacy switch, as Settings shows it: on or off.
pub struct PrivacySwitchRecord {
    config: &'static Config,
}

impl PrivacySwitchRecord {
    pub fn new(config: &'static Config) -> Self {
        Self { config }
    }
}

#[async_trait]
impl RecordStore for PrivacySwitchRecord {
    /// The live switch every gate reads, which [`crate::privacy::master_switch::apply`] moves
    /// with the record.
    async fn read(&self, _entry: &Entry) -> Result<Value, String> {
        Ok(Value::Bool(crate::privacy::privacy_tiers_enabled()))
    }

    async fn write(&self, entry: &Entry, value: &Value, standing: Standing) -> Result<(), String> {
        let Some(on) = value.as_bool() else {
            return Err(format!("{} is on or off.", entry.label));
        };
        apply_privacy_tiers(self.config, on, standing).await
    }
}

/// Turn the tier system on or off for a settings change, as Settings > Privacy does.
///
/// The panel sends the confirmation phrase with both directions, and the person types it only
/// to turn protection off. So the phrase goes with a change the person approved (the card and,
/// to turn it off, the computer's sign-in stand where the typing stood) and with turning
/// protection on, which is the safe direction and asks no proof at its door (decision O-2). A
/// chat's own request to turn it off carries no phrase, and the chain refuses it with the
/// door's own sentence before anything is asked or written.
async fn apply_privacy_tiers(config: &Config, on: bool, standing: Standing) -> Result<(), String> {
    let write_as = WriteStanding::from_settings(standing);
    let value = Value::String(if on { "on" } else { "off" }.to_string());
    let confirm = (on || standing.is_person()).then_some(PRIVACY_TIERS_DISABLE_PHRASE);
    let change = ConfigChange::Write {
        value: &value,
        is_secret: false,
        confirm,
    };
    if let Some(refused) =
        config_write_refusal(config, PRIVACY_TIERS_CONFIG_KEY, change, &write_as).await
    {
        return Err(refused.message);
    }
    crate::privacy::master_switch::apply(config, on, &write_as)
        .await
        .map_err(|refused| refused.to_string())
}

/// The cross-institution mixing policy, as Settings shows it: `strict`, `standard` or `open`.
pub struct MixingRecord {
    config: &'static Config,
}

impl MixingRecord {
    pub fn new(config: &'static Config) -> Self {
        Self { config }
    }
}

#[async_trait]
impl RecordStore for MixingRecord {
    /// The policy this process enforces, which [`crate::privacy::mixing::apply`] moves with the
    /// record.
    async fn read(&self, _entry: &Entry) -> Result<Value, String> {
        Ok(Value::String(mixing::policy().as_str().to_string()))
    }

    async fn write(&self, _entry: &Entry, value: &Value, standing: Standing) -> Result<(), String> {
        apply_mixing_policy(self.config, value, standing).await
    }
}

/// Move the mixing policy for a settings change, through the configuration routes' chain and
/// then the policy's own writer, which asks the person's proof in every direction.
async fn apply_mixing_policy(
    config: &Config,
    value: &Value,
    standing: Standing,
) -> Result<(), String> {
    let write_as = WriteStanding::from_settings(standing);
    let change = ConfigChange::Write {
        value,
        is_secret: false,
        confirm: None,
    };
    if let Some(refused) =
        config_write_refusal(config, MIXING_POLICY_CONFIG_KEY, change, &write_as).await
    {
        return Err(refused.message);
    }
    crate::privacy::mixing::apply(config, value, &write_as)
        .await
        .map_err(|refused| refused.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::registry::registry;
    use serde_json::json;

    fn temp_config() -> (tempfile::TempDir, &'static Config) {
        let dir = tempfile::tempdir().unwrap();
        let config: &'static Config = Box::leak(Box::new(
            Config::new_with_file_secrets(
                dir.path().join("config.yaml"),
                dir.path().join("s.yaml"),
            )
            .unwrap(),
        ));
        (dir, config)
    }

    /// A chat's own request to turn protection off is refused by the chain with the sentence
    /// the configuration routes give a request without the typed phrase, before the computer's
    /// sign-in is asked and before any record is written.
    #[tokio::test]
    async fn the_chat_cannot_turn_the_switch_off() {
        let (dir, config) = temp_config();
        let entry = registry().entry("privacy.tiers").unwrap();
        let store = PrivacySwitchRecord::new(config);
        let refused = store
            .write(entry, &json!(false), Standing::Agent)
            .await
            .unwrap_err();
        assert_eq!(
            refused,
            crate::settings::write_gate::master_switch_refusal(PRIVACY_TIERS_CONFIG_KEY)
        );
        assert!(
            crate::privacy::privacy_tiers_enabled(),
            "the live switch moved"
        );
        let written: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert!(
            !written
                .iter()
                .any(|name| name.to_string_lossy().contains("privacy")),
            "a privacy record was written: {written:?}"
        );
        assert!(store
            .write(entry, &json!("off"), Standing::Agent)
            .await
            .unwrap_err()
            .contains("on or off"));
    }

    /// A chat's own request to move the mixing policy, in either direction, is refused with the
    /// sentence the configuration routes' mixing arm gives a caller holding only the daemon
    /// secret.
    #[tokio::test]
    async fn the_chat_cannot_move_the_mixing_policy() {
        let (_dir, config) = temp_config();
        let entry = registry().entry("privacy.mixing").unwrap();
        let store = MixingRecord::new(config);
        let before = store.read(entry).await.unwrap();
        for to in ["strict", "standard", "open"] {
            let refused = store
                .write(entry, &json!(to), Standing::Agent)
                .await
                .unwrap_err();
            assert_eq!(refused, mixing::NEEDS_USER, "{to}");
        }
        assert_eq!(store.read(entry).await.unwrap(), before);
    }
}
