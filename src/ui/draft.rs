//! Replay explicit edits so undo also retracts automatic companion changes.
//! Backup restores already contain exact values and must never infer others.
use crate::profiles::{self, Change, Setting, Snapshot};
use anyhow::{Context, Result, ensure};

#[derive(Default, Clone)]
pub struct Draft {
    base: Vec<Change>,
    actions: Vec<Change>,
    owners: Vec<(u32, u32)>,
}
#[derive(Clone, Copy)]
pub enum Action {
    Set(u32),
    Reset,
    Undo,
}

impl Draft {
    pub fn source(&self, id: u32) -> u32 {
        self.owners.iter().find(|p| p.0 == id).map_or(id, |p| p.1)
    }

    pub fn stage(
        &mut self,
        snapshot: &Snapshot,
        changes: &mut Vec<Change>,
        edits: &[(u32, Action)],
    ) -> Result<()> {
        let mut next = self.clone();
        if next.actions.is_empty() && next.base.is_empty() {
            next.base = changes.clone();
        }
        for &(id, action) in edits {
            let owner = if matches!(action, Action::Undo) {
                next.source(id)
            } else {
                id
            };
            next.actions.retain(|c| c.id != owner);
            next.base.retain(|c| c.id != owner);
            if !matches!(action, Action::Undo) {
                next.actions.push(Change {
                    id,
                    value: match action {
                        Action::Set(v) => Some(v),
                        _ => None,
                    },
                });
            }
        }
        let mut pending = next.base.clone();
        next.owners.clear();
        for c in &next.actions {
            let original = snapshot
                .settings
                .iter()
                .find(|s| s.id == c.id)
                .context("Unknown profile setting")?;
            let mut insert = |change: Change| {
                // A compatible direct edit takes precedence over an inferred
                // prerequisite, even if it pins the same inherited value.
                if change.id != c.id
                    && pending.contains(&change)
                    && !next
                        .owners
                        .iter()
                        .any(|&(id, owner)| id == change.id && id != owner)
                {
                    return;
                }
                pending.retain(|p| p.id != change.id);
                next.owners.retain(|p| p.0 != change.id);
                next.owners.push((change.id, c.id));
                pending.push(change);
            };
            insert(c.clone());
            for (id, required) in profiles::related(c.id, c.value.unwrap_or(original.value)) {
                let spec = profiles::spec(id).context("Unknown linked setting")?;
                if c.value.is_none() && !spec.hidden {
                    continue;
                }
                let Some(previous) = snapshot.settings.iter().find(|s| s.id == id) else {
                    // Optional companions vary between driver branches.
                    ensure!(
                        spec.extended && !spec.hidden,
                        "{} is missing on this driver",
                        spec.name
                    );
                    continue;
                };
                let value = c.value.and_then(|_| {
                    // Reuse a value that's already effective without pinning
                    // an inherited choice to a new per-game override.
                    (previous.overridden
                        || previous.implicit
                        || previous.value != required
                        || next
                            .actions
                            .iter()
                            .any(|item| item.id == id && item.value == Some(required))
                        || next
                            .base
                            .iter()
                            .any(|item| item.id == id && item.value == Some(required)))
                    .then_some(required)
                });
                insert(Change { id, value });
            }
        }
        let validated = profiles::validate(snapshot, &pending)?;
        *changes = validated;
        *self = if changes.is_empty() {
            Self::default()
        } else {
            next
        };
        Ok(())
    }
}

pub fn resettable(s: &Setting, snap: &Snapshot) -> bool {
    if s.overridden {
        return profiles::spec(s.id).is_some_and(|m| m.allows(s.value));
    }
    profiles::related(s.id, s.value).iter().any(|&(id, _)| {
        profiles::spec(id).is_some_and(|m| m.hidden)
            && snap.settings.iter().any(|p| p.id == id && p.overridden)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvidia_profile_sys as nv;
    fn snapshot() -> Snapshot {
        Snapshot {
            named: false,
            profile: "Example".into(),
            exe: Some("game.exe".into()),
            settings: profiles::SPECS
                .iter()
                .map(|s| Setting {
                    id: s.id,
                    overridden: false,
                    implicit: false,
                    value: 0,
                })
                .collect(),
        }
    }
    #[test]
    fn undo_tracks_shared_dlss_dependencies() {
        let s = snapshot();
        let mut d = Draft::default();
        let mut changes = vec![];
        let sr = nv::NGX_DLSS_SR_OVERRIDE_ID as u32;
        let mode = nv::NGX_DLSS_SR_MODE_ID as u32;
        let model = nv::NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION_ID as u32;
        let stream = nv::SL_DLSS_OVERRIDE_ID as u32;
        d.stage(
            &s,
            &mut changes,
            &[(mode, Action::Set(2)), (model, Action::Set(11))],
        )
        .unwrap();
        assert_eq!(d.source(sr), model);
        d.stage(&s, &mut changes, &[(model, Action::Undo)]).unwrap();
        assert_eq!(d.source(sr), mode);
        assert!(changes.contains(&Change {
            id: stream,
            value: Some(1)
        }));
        d.stage(&s, &mut changes, &[(mode, Action::Undo)]).unwrap();
        assert!(changes.is_empty());
    }
    #[test]
    fn inherited_values_and_exact_restore() {
        let mut s = snapshot();
        let sr = nv::NGX_DLSS_SR_OVERRIDE_ID as u32;
        let mode = nv::NGX_DLSS_SR_MODE_ID as u32;
        let fps = nv::FRL_FPS_ID as u32;
        let mut d = Draft::default();
        let mut v = vec![Change {
            id: mode,
            value: Some(2),
        }];
        d.stage(&s, &mut v, &[(fps, Action::Set(120))]).unwrap();
        assert_eq!(v.len(), 2);
        s.settings.iter_mut().find(|x| x.id == sr).unwrap().value = 1;
        d.stage(&s, &mut v, &[(mode, Action::Set(0))]).unwrap();
        assert!(!v.iter().any(|c| c.id == sr));
        assert!(v.contains(&Change {
            id: mode,
            value: Some(0)
        }));
        let before = v.clone();
        assert!(d.stage(&s, &mut v, &[(fps, Action::Set(2))]).is_err());
        assert_eq!(v, before);
    }
    #[test]
    fn direct_overrides_survive_compatible_prerequisites() {
        let mut s = snapshot();
        let sr = nv::NGX_DLSS_SR_OVERRIDE_ID as u32;
        let mode = nv::NGX_DLSS_SR_MODE_ID as u32;
        s.settings.iter_mut().find(|x| x.id == sr).unwrap().value = 1;
        let mut d = Draft::default();
        let mut v = vec![];
        d.stage(&s, &mut v, &[(sr, Action::Set(1)), (mode, Action::Set(2))])
            .unwrap();
        assert_eq!(d.source(sr), sr);
        assert!(v.contains(&Change {
            id: sr,
            value: Some(1)
        }));
        d.stage(&s, &mut v, &[(mode, Action::Undo)]).unwrap();
        assert_eq!(
            v,
            [Change {
                id: sr,
                value: Some(1)
            }]
        );
    }

    #[test]
    fn resetting_gsync_removes_hidden_companions() {
        let mut s = snapshot();
        let mode = nv::VRRREQUESTSTATE_ID as u32;
        for item in &mut s.settings {
            item.overridden = true;
        }
        let mut d = Draft::default();
        let mut changes = vec![];
        d.stage(&s, &mut changes, &[(mode, Action::Reset)]).unwrap();
        assert_eq!(changes.len(), 3);
        assert!(changes.iter().all(|x| x.value.is_none()));
    }
}
