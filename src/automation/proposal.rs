use super::*;
use crate::{
    backups,
    profiles::{self, Change, Snapshot},
    ui::draft::{Action, Draft},
    updater,
};
use sha2::{Digest, Sha256};

pub(crate) struct Plan {
    pub snapshot: Snapshot,
    pub changes: Vec<Change>,
    pub draft: Draft,
    /// Saved overrides a restore can't bring back on this driver or GPU.
    pub skipped: Vec<&'static str>,
    pub backup_only: bool,
}

pub(super) fn snapshot(name: &str) -> Result<Snapshot> {
    if name == "global" {
        return profiles::read(None);
    }
    ensure!(
        !name.is_empty() && !name.chars().any(char::is_control),
        "Invalid profile name"
    );
    let profile = profiles::driver_profiles()?
        .into_iter()
        .find(|p| p.name == name)
        .context("Use an exact profile name from list_profiles, or global")?;
    profiles::named(&profile.name)
}

pub(super) fn backup_id(b: &backups::Backup) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(b)?)))
}

pub(super) fn list() -> Result<Vec<Value>> {
    let (records, _) = backups::list(&updater::data_dir()?.join("backups"))?;
    records
        .iter()
        .map(|b| {
            Ok(json!({"id":backup_id(b)?,"date":b.stamp,"driver":b.driver,
        "profile":b.snapshot.profile,"automatic":b.automatic}))
        })
        .collect()
}

fn edits(values: &Value) -> Result<Vec<(u32, Action)>> {
    let values = values.as_array().context("Specify a list of changes")?;
    ensure!(
        (1..=32).contains(&values.len()),
        "Specify between 1 and 32 settings"
    );
    let mut edits = Vec::new();
    for entry in values {
        let obj = entry
            .as_object()
            .context("Each change must contain id and value")?;
        ensure!(
            obj.len() == 2 && obj.contains_key("id") && obj.contains_key("value"),
            "Each change requires both id and value. Use null for reset."
        );
        let id: u32 = serde_json::from_value(entry["id"].clone())?;
        let spec = profiles::spec(id)
            .filter(|s| !s.hidden)
            .context("Unknown or internal setting")?;
        ensure!(
            !edits.iter().any(|&(key, _)| key == id),
            "Duplicate change for {}",
            spec.name
        );
        let action = if entry["value"].is_null() {
            Action::Reset
        } else {
            let v: u32 = serde_json::from_value(entry["value"].clone())?;
            ensure!(spec.allows(v), "Invalid value for {}", spec.name);
            Action::Set(v)
        };
        edits.push((id, action));
    }
    Ok(edits)
}

pub(crate) fn build(request: &Value) -> Result<Plan> {
    let obj = request.as_object().context("Expected an object")?;
    if let Some(id) = request.get("restore_id") {
        ensure!(
            obj.len() == 1 && id.as_str().is_some_and(|s| s.len() == 64),
            "Restore accepts only one backup ID"
        );
        let (records, _) = backups::list(&updater::data_dir()?.join("backups"))?;
        let b = records
            .iter()
            .find(|b| backup_id(b).ok().as_deref() == id.as_str())
            .context("Backup unavailable")?;
        let plan = backups::restore(b)?;
        return Ok(Plan {
            snapshot: plan.snapshot,
            changes: plan.changes,
            skipped: plan.skipped,
            draft: Draft::default(),
            backup_only: false,
        });
    }
    let name = request["profile"]
        .as_str()
        .context("Select a profile explicitly")?;
    ensure!(obj.len() == 2, "Specify profile and changes or backup_only");
    let backup_only = request["backup_only"] == true;
    let actions = if backup_only {
        vec![]
    } else {
        edits(&request["changes"])?
    };
    let snapshot = snapshot(name)?;
    let mut changes = vec![];
    let mut draft = Draft::default();
    if !backup_only {
        draft.stage(&snapshot, &mut changes, &actions)?;
        for (id, action) in actions {
            let new = changes
                .iter()
                .find(|c| c.id == id)
                .map(|c| c.value)
                .or_else(|| {
                    snapshot
                        .settings
                        .iter()
                        .find(|s| s.id == id)
                        .map(|s| s.overridden.then_some(s.value))
                });
            let wanted = if let Action::Set(v) = action {
                Some(v)
            } else {
                None
            };
            ensure!(
                new == Some(wanted),
                "Incompatible linked settings. Preview each edit individually."
            );
        }
    }
    Ok(Plan {
        snapshot,
        changes,
        draft,
        skipped: vec![],
        backup_only,
    })
}

impl Plan {
    pub(super) fn preview(&self) -> Value {
        let changes=self.changes.iter().map(|c|{
            let s=self.snapshot.settings.iter().find(|s|s.id==c.id);
            json!({"id":c.id,"name":profiles::spec(c.id).map(|s|s.name),
                "before":s.filter(|s|!s.implicit).map(|s|s.value),"was_overridden":s.is_some_and(|s|s.overridden),
                "new_override":c.value,"requested_by":self.draft.source(c.id)})
        }).collect::<Vec<_>>();
        json!({"profile":self.snapshot.profile,"backup_only":self.backup_only,"changes":changes,
            "unavailable":self.skipped,"applied":false})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_value_does_not_mean_reset() {
        let spec = profiles::SPECS.iter().find(|s| !s.hidden).unwrap();
        assert!(edits(&json!([{"id":spec.id}])).is_err());
        assert!(edits(&json!([{"id":spec.id,"value":null}])).is_ok());
        assert!(edits(&json!([{"id":spec.id,"value":null},{"id":spec.id,"value":null}])).is_err());
        assert!(edits(&json!([{"id":spec.id,"value":-1}])).is_err());
        let hidden = profiles::SPECS.iter().find(|s| s.hidden).unwrap();
        assert!(edits(&json!([{"id":hidden.id,"value":null}])).is_err());
        assert!(build(&json!({"restore_id":"C:/files/x","profile":"global"})).is_err());
    }
}
