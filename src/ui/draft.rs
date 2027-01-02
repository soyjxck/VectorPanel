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

fn pending_value(pending: &[Change], id: u32) -> Option<Option<u32>> {
    pending.iter().find(|p| p.id == id).map(|p| p.value)
}

/// The override a setting ends up with once the pending changes are saved.
fn final_override(pending: &[Change], s: &Setting) -> Option<u32> {
    pending_value(pending, s.id).unwrap_or(s.overridden.then_some(s.value))
}

/// True if a reset of `owner` should also remove its visible companion. Keep
/// values that differ or that another override still needs.
fn leftover(
    snapshot: &Snapshot,
    pending: &[Change],
    owner: &Setting,
    (id, required): (u32, u32),
) -> bool {
    let setting = |id| snapshot.settings.iter().find(|s| s.id == id);
    owner.overridden
        && pending_value(pending, id).is_none()
        && setting(id).is_some_and(|s| s.overridden && s.value == required)
        && !snapshot.settings.iter().any(|s| {
            s.id != owner.id
                && final_override(pending, s)
                    .is_some_and(|v| profiles::related(s.id, v).contains(&(id, required)))
        })
}

/// The mode change that belongs to clearing a scale or multiplier.
fn mode_off(snapshot: &Snapshot, pending: &[Change], cleared: &Change) -> Option<Change> {
    if cleared.value.is_some_and(|v| v != 0) {
        return None;
    }
    let mode = profiles::mode_for(cleared.id)?;
    let setting = |id| snapshot.settings.iter().find(|s| s.id == id);
    let value = |s: &Setting| pending_value(pending, s.id).unwrap_or(Some(s.value));
    let current = setting(mode.id)?;
    let needed = mode
        .needed_by
        .iter()
        .filter_map(|&id| setting(id))
        .any(|s| value(s).is_some_and(|v| v != 0));
    if value(current) != Some(mode.on) || needed {
        return None;
    }
    // A reset leaves an inherited mode alone. Off has to overrule it.
    let value = cleared.value.map(|_| mode.off);
    (value.is_some() || current.overridden).then_some(Change { id: mode.id, value })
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
            let mut insert = |pending: &mut Vec<Change>, change: Change| {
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
            insert(&mut pending, c.clone());
            for (id, required) in profiles::related(c.id, c.value.unwrap_or(original.value)) {
                let spec = profiles::spec(id).context("Unknown linked setting")?;
                if c.value.is_none()
                    && !spec.hidden
                    && !leftover(snapshot, &pending, original, (id, required))
                {
                    continue;
                }
                let Some(previous) = snapshot.settings.iter().find(|s| s.id == id) else {
                    // Optional companions vary between driver branches.
                    ensure!(
                        (spec.extended || spec.optional) && !spec.hidden,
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
                insert(&mut pending, Change { id, value });
            }
            if let Some(change) = mode_off(snapshot, &pending, c) {
                insert(&mut pending, change);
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

    const LOW_LATENCY: u32 = 0x0005_F543;
    const QUEUE: u32 = nv::PRERENDERLIMIT_ID as u32;
    const SR: u32 = nv::NGX_DLSS_SR_OVERRIDE_ID as u32;
    const SR_MODE: u32 = nv::NGX_DLSS_SR_MODE_ID as u32;
    const SR_MODEL: u32 = nv::NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION_ID as u32;
    const SR_RATIO: u32 = nv::NGX_DLSS_SR_OVERRIDE_SCALING_RATIO_ID as u32;
    const STREAMLINE: u32 = nv::SL_DLSS_OVERRIDE_ID as u32;
    const FRAME_MODE: u32 = nv::NGX_DLSSG_MODE_ID as u32;
    const DYNAMIC_COUNT: u32 = nv::NGX_DLSSG_DYNAMIC_MULTI_FRAME_COUNT_MAX_ID as u32;
    const DYNAMIC_FPS: u32 = nv::NGX_DLSSG_DYNAMIC_TARGET_FRAME_RATE_ID as u32;
    const CUSTOM: u32 = nv::NGX_DLSS_SR_MODE_NGX_DLSS_SR_MODE_CUSTOM as u32;
    const GAME: u32 = nv::NGX_DLSS_SR_MODE_NGX_DLSS_SR_MODE_SNIPPET_CONTROLLED as u32;

    fn overridden(values: &[(u32, u32)]) -> Snapshot {
        let mut s = snapshot();
        for &(id, value) in values {
            let item = s.settings.iter_mut().find(|s| s.id == id).unwrap();
            item.value = value;
            item.overridden = true;
        }
        s
    }
    fn staged(s: &Snapshot, edits: &[(u32, Action)]) -> Vec<(u32, Option<u32>)> {
        let mut changes = vec![];
        Draft::default().stage(s, &mut changes, edits).unwrap();
        let mut list: Vec<_> = changes.into_iter().map(|c| (c.id, c.value)).collect();
        list.sort();
        list
    }
    fn sorted<const N: usize>(mut list: [(u32, Option<u32>); N]) -> Vec<(u32, Option<u32>)> {
        list.sort();
        list.to_vec()
    }

    #[test]
    fn dlss_edits_work_on_drivers_without_streamline() {
        let mut s = snapshot();
        s.settings.retain(|s| s.id != STREAMLINE);
        let changes = staged(&s, &[(SR_MODEL, Action::Set(11))]);
        assert!(changes.contains(&(SR_MODEL, Some(11))) && changes.contains(&(SR, Some(1))));
        assert!(!changes.iter().any(|c| c.0 == STREAMLINE));
        s.settings.retain(|s| s.id != SR);
        let mut changes = vec![];
        let result = Draft::default().stage(&s, &mut changes, &[(SR_MODEL, Action::Set(11))]);
        assert!(result.is_err());
    }

    #[test]
    fn reset_removes_a_visible_companion_only_if_it_still_matches() {
        let s = overridden(&[(LOW_LATENCY, 1), (QUEUE, 1)]);
        let reset = [(LOW_LATENCY, Action::Reset)];
        assert_eq!(
            staged(&s, &reset),
            sorted([(LOW_LATENCY, None), (QUEUE, None)])
        );
        let s = overridden(&[(LOW_LATENCY, 1), (QUEUE, 3)]);
        assert_eq!(staged(&s, &reset), [(LOW_LATENCY, None)]);
        // A direct edit in the same draft wins, in either order.
        let s = overridden(&[(LOW_LATENCY, 1), (QUEUE, 1)]);
        let expected = sorted([(LOW_LATENCY, None), (QUEUE, Some(2))]);
        let edit = (QUEUE, Action::Set(2));
        assert_eq!(staged(&s, &[edit, reset[0]]), expected);
        assert_eq!(staged(&s, &[reset[0], edit]), expected);
    }

    #[test]
    fn reset_keeps_companions_that_another_override_needs() {
        let s = overridden(&[(SR_MODEL, 11), (SR_MODE, 2), (SR, 1), (STREAMLINE, 1)]);
        let model = (SR_MODEL, Action::Reset);
        let mode = (SR_MODE, Action::Reset);
        assert_eq!(staged(&s, &[model]), [(SR_MODEL, None)]);
        assert_eq!(
            staged(&s, &[model, mode]),
            sorted([
                (SR_MODEL, None),
                (SR_MODE, None),
                (SR, None),
                (STREAMLINE, None)
            ])
        );
    }

    #[test]
    fn clearing_a_scale_hands_quality_back_to_the_game() {
        let s = overridden(&[(SR_RATIO, 67), (SR_MODE, CUSTOM), (SR, 1)]);
        assert_eq!(
            staged(&s, &[(SR_RATIO, Action::Set(0))]),
            sorted([(SR_RATIO, Some(0)), (SR_MODE, Some(GAME))])
        );
        assert_eq!(
            staged(&s, &[(SR_RATIO, Action::Reset)]),
            sorted([(SR_RATIO, None), (SR_MODE, None), (SR, None)])
        );
        // A scale that is already Off can still have left the mode behind.
        let s = overridden(&[(SR_RATIO, 0), (SR_MODE, CUSTOM)]);
        assert_eq!(
            staged(&s, &[(SR_RATIO, Action::Reset)]),
            sorted([(SR_RATIO, None), (SR_MODE, None)])
        );
        let s = overridden(&[(SR_RATIO, 67), (SR_MODE, 2)]);
        assert_eq!(
            staged(&s, &[(SR_RATIO, Action::Set(0))]),
            [(SR_RATIO, Some(0))]
        );
    }

    #[test]
    fn dynamic_mode_stays_until_its_last_value_is_cleared() {
        let dynamic = nv::NGX_DLSSG_MODE_DYNAMIC as u32;
        let s = overridden(&[
            (FRAME_MODE, dynamic),
            (DYNAMIC_COUNT, 3),
            (DYNAMIC_FPS, 120),
        ]);
        let count = (DYNAMIC_COUNT, Action::Set(0));
        let fps = (DYNAMIC_FPS, Action::Set(0));
        assert_eq!(staged(&s, &[count]), [(DYNAMIC_COUNT, Some(0))]);
        assert_eq!(
            staged(&s, &[count, fps]),
            sorted([
                (DYNAMIC_COUNT, Some(0)),
                (DYNAMIC_FPS, Some(0)),
                (FRAME_MODE, Some(0))
            ])
        );
    }
}
