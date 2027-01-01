use super::*;
use crate::{
    app_release, catalog, display, drivers, game_settings, hardware, library, performance,
    profiles, supersampling, updater,
};

pub(super) fn list(review: bool) -> Vec<Value> {
    let mut all = vec![];
    let mut add = |name: &str, description: &str, properties: Value, required: &[&str]| {
        all.push(json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
            "annotations":{"readOnlyHint":!name.starts_with("review_"),"destructiveHint":false,"openWorldHint":matches!(name,"check_drivers"|"check_app")}}));
    };
    let search = json!({"query":{"type":"string","maxLength":128},"offset":{"type":"integer","minimum":0,"maximum":100000}});
    let profile = json!({"type":"string","minLength":1,"maxLength":2048,"description":"Exact name from list_profiles or global"});
    let edit = json!({"profile":profile,"changes":{"type":"array","minItems":1,"maxItems":32,"items":{"type":"object",
        "properties":{"id":{"type":"integer"},"value":{"type":["integer","null"]}},"required":["id","value"],"additionalProperties":false}},
        "restore_id":{"type":"string","description":"ID from list_backups. Use alone."},
        "backup_only":{"type":"boolean","description":"Set to true with profile to back up instead of editing."}});
    add(
        "system_info",
        "List detected GPUs, VRAM in bytes and installed app and driver versions.",
        json!({}),
        &[],
    );
    add(
        "gpu_metrics",
        "Read live NVML temperature, utilization, clocks, power, VRAM and fan readings. Null means unavailable.",
        json!({}),
        &[],
    );
    add(
        "list_displays",
        "Read current and preferred resolutions plus observed above-native modes. The latter may include DSR or DLDSR.",
        json!({}),
        &[],
    );
    add(
        "check_drivers",
        "Query NVIDIA for signed installer candidates for an installed adapter. No downloads or installations.",
        json!({"adapter":{"type":"integer","minimum":0,"maximum":128},"channel":{"type":"string","enum":["game-ready","studio"]}}),
        &[],
    );
    add(
        "check_app",
        "Check GitHub for an app update using the existing sign-in. Does not download the package.",
        json!({}),
        &[],
    );
    add(
        "list_games",
        "Discover installed games using configured local sources, without returning file paths. Results have 40 items per page.",
        search.clone(),
        &[],
    );
    add(
        "list_presets",
        "Search the offline game catalogue by title or game ID. Returns 40 games per page.",
        search.clone(),
        &[],
    );
    add(
        "game_settings",
        "For a catalogue ID, list exact reference GPU/resolution pairs and community presets. Specify gpu and resolution together or a community preset name to compare with supported local files.",
        json!({"game":{"type":"string"},"gpu":{"type":"string"},"resolution":{"type":"string"},"community":{"type":"string"}}),
        &["game"],
    );
    add(
        "list_profiles",
        "Find NVIDIA driver profiles by name or executable, including games that are not installed. Returns 40 per page.",
        search.clone(),
        &[],
    );
    add(
        "read_profile",
        "Read editable driver options and allowed values. Optional query filters by name or category, such as DLSS.",
        json!({"profile":profile,"query":{"type":"string"}}),
        &["profile"],
    );
    add(
        "list_backups",
        "List local profile snapshots by date with stable IDs. Returns 40 per page.",
        search,
        &[],
    );
    add(
        "preview_profile",
        "Preview a named profile and changes (null resets an override), or restore_id alone. Returns linked changes without saving anything.",
        edit.clone(),
        &[],
    );
    add(
        "hud_metrics",
        "Return recent numeric frame timing, GPU, CPU, RAM and driver DLSS feedback from this running copy's HUD. Evaluated means the driver reported evaluation. The FG count is a requested target. Null means unknown. Never starts monitoring.",
        json!({}),
        &[],
    );
    add(
        "capture_status",
        "Read the running VectorPanel instance's capture mode (idle, record, replay or both), replay readiness, microphone setting and HUD state. No media or paths are returned.",
        json!({}),
        &[],
    );
    if review {
        add(
            "review_capture",
            "Request a capture action in the running VectorPanel UI. Requires the user's confirmation for the currently selected source. Check capture_status afterwards.",
            json!({"action":{"type":"string","enum":["record","replay","save_replay","stop"]}}),
            &["action"],
        );
        add(
            "review_game",
            "Request interactive review of compatible local game settings. Specify game and exact gpu + resolution or community from game_settings. Optionally restrict changes to this preset's listed labels. The user must approve in VectorPanel.",
            json!({"game":{"type":"string"},"gpu":{"type":"string"},"resolution":{"type":"string"},"community":{"type":"string"},"labels":{"type":"array","minItems":1,"maxItems":100,"items":{"type":"string"}}}),
            &["game"],
        );
        add(
            "review_profile",
            "Request human review in a separate VectorPanel window. Use profile with changes, profile with backup_only true, or restore_id alone. A request is never proof of application.",
            edit,
            &[],
        );
    }
    all
}

fn validate(args: &Value, schema: &Value) -> Result<()> {
    let args = args.as_object().context("Expected object")?;
    for key in schema["required"].as_array().unwrap() {
        ensure!(
            args.contains_key(key.as_str().unwrap()),
            "Missing argument {key}"
        );
    }
    for (key, v) in args {
        let field = schema["properties"].get(key).context("Unknown argument")?;
        let ok = match field["type"].as_str() {
            Some("integer") => v
                .as_u64()
                .is_some_and(|n| n <= field["maximum"].as_u64().unwrap_or(u32::MAX as u64)),
            Some("boolean") => v.is_boolean(),
            Some("string") => v.as_str().is_some_and(|s| {
                !s.chars().any(char::is_control)
                    && s.len() <= field["maxLength"].as_u64().unwrap_or(2048) as usize
                    && s.len() >= field["minLength"].as_u64().unwrap_or(0) as usize
            }),
            Some("array") => v.is_array(),
            _ => false,
        };
        ensure!(
            ok && field["enum"]
                .as_array()
                .is_none_or(|items| items.contains(v)),
            "Invalid argument {key}"
        );
    }
    Ok(())
}

fn page(iter: impl Iterator<Item = Value>, offset: usize) -> Value {
    let mut items = iter.skip(offset).take(41).collect::<Vec<_>>();
    let next = (items.len() > 40).then_some(offset + 40);
    items.truncate(40);
    json!({"items":items,"next_offset":next})
}

pub(super) fn call(session: &mut Session, name: &str, args: &Value) -> Result<Value> {
    let descriptor = list(session.review)
        .into_iter()
        .find(|v| v["name"] == name)
        .context("Unknown or disabled tool. Use cli tools to list available tools.")?;
    validate(args, &descriptor["inputSchema"])?;
    let q = args["query"].as_str().unwrap_or_default().to_lowercase();
    let matches = |s: &str| s.to_lowercase().contains(&q);
    let offset = args["offset"].as_u64().unwrap_or(0) as usize;
    let result = match name {
        "hud_metrics" => crate::tray::metrics::latest(),
        "capture_status" => {
            crate::tray::capture_status().unwrap_or_else(|| json!({"running":false}))
        }
        "review_capture" => {
            use crate::tray::Action;
            let action = match args["action"].as_str() {
                Some("record") => Action::ReviewRecord,
                Some("replay") => Action::ReviewReplay,
                Some("save_replay") => Action::ReviewSave,
                Some("stop") => Action::ReviewStop,
                _ => bail!("Unknown capture action."),
            };
            let state =
                crate::tray::capture_status().context("Open this copy of VectorPanel first.")?;
            ensure!(
                state["review_blocked"] == false,
                "Finish the active dialog first."
            );
            ensure!(
                crate::tray::open_existing(action),
                "VectorPanel did not accept the review request."
            );
            json!({"status":"review_requested","action":args["action"]})
        }
        "system_info" => {
            let adapters = hardware::adapters()?
                .iter()
                .enumerate()
                .map(|(i, g)| json!({"adapter": i, "name": g.name, "memory_bytes": g.memory}))
                .collect::<Vec<_>>();
            json!({"version":env!("CARGO_PKG_VERSION"), "driver":hardware::driver_version().ok(), "adapters":adapters})
        }
        "gpu_metrics" => {
            let mut readings = serde_json::to_value(performance::snapshot()?)?;
            // UUIDs are used locally to guard writes, never needed for telemetry.
            if let Some(items) = readings.as_array_mut() {
                for item in items {
                    if let Some(obj) = item.as_object_mut() {
                        obj.remove("uuid");
                    }
                }
            }
            json!({"gpus": readings})
        }
        "list_displays" => {
            let targets = supersampling::detect().unwrap_or_default();
            let screens = display::screens().into_iter().map(|s| {
                let t = targets.iter().find(|o| o.screen.device_name() == s.device_name());
                json!({
                    "name":s.name, "device":s.device_name(), "gpu":s.adapter, "primary":s.primary,
                    "current":s.current, "native":t.map(|o|o.native), "above_native":t.map(|o|&o.modes)
                })
            }).collect::<Vec<_>>();
            json!({"displays":screens})
        }
        "check_app" => json!({
            "installed":env!("CARGO_PKG_VERSION"), "available":app_release::check()?.map(|r|r.version)
        }),
        "check_drivers" => driver_history(args)?,
        "list_games" => {
            let games = library::discover(sources()?);
            let found = games.iter()
                .filter(|g| matches(&g.name) && (g.game || catalog::matched(g).is_some()))
                .map(|g|json!({"name":g.name, "source":g.source, "game":catalog::matched(g).map(|game|&game.id)}));
            page(found, offset)
        }
        "list_presets" => {
            let games = catalog::games().iter().filter(|g| matches(&g.title) || matches(&g.id)).map(|g| {
                json!({"game":g.id, "title":g.title, "file_editing":game_settings::supports(&g.id),
                       "nvidia":g.nvidia.is_some(), "community":g.profiles.len()})
            });
            page(games, offset)
        }
        "game_settings" => settings(args)?,
        "review_game" => {
            crate::ui::automation::game_plan(args)?;
            session.show(args)?
        }
        "list_profiles" => {
            let all = profiles::driver_profiles()?;
            let found = all
                .iter()
                .filter(|p| matches(&p.name) || p.executables.iter().any(|s| matches(s)))
                .map(|p| {
                    let names = p
                        .executables
                        .iter()
                        .filter_map(|exe| std::path::Path::new(exe).file_name()?.to_str())
                        .take(12)
                        .collect::<Vec<_>>();
                    json!({"name":p.name,"user_created":p.custom,"executables":names})
                });
            page(found, offset)
        }
        "read_profile" => {
            let snap = proposal::snapshot(args["profile"].as_str().context("Missing profile")?)?;
            let settings = snap.settings.iter().filter_map(|s| {
                let spec = profiles::spec(s.id)?;
                let group = format!("{:?}", spec.group);
                if spec.hidden || !(matches(spec.name) || matches(&group)) { return None; }
                Some(json!({"id":s.id, "name":spec.name, "category":group, "value":(!s.implicit).then_some(s.value),
                    "overridden":s.overridden, "choices":spec.choices, "range":spec.numeric}))
            }).collect::<Vec<_>>();
            json!({"target":args["profile"],"profile":snap.profile,"settings":settings})
        }
        "list_backups" => page(
            proposal::list()?
                .into_iter()
                .filter(|v| matches(v["profile"].as_str().unwrap_or_default())),
            offset,
        ),
        "preview_profile" | "review_profile" => {
            let plan = proposal::build(args)?;
            if name == "review_profile" && (plan.backup_only || !plan.changes.is_empty()) {
                session.show(args)?
            } else {
                plan.preview()
            }
        }
        _ => bail!("Unknown tool"),
    };
    Ok(result)
}

fn driver_history(args: &Value) -> Result<Value> {
    let adapter = args["adapter"].as_u64().unwrap_or(0) as usize;
    let channel = if args["channel"] == "studio" {
        drivers::Branch::Studio
    } else {
        drivers::Branch::GameReady
    };
    let gpus = hardware::adapters()?;
    let gpu = gpus.get(adapter).context("No such adapter")?;
    let releases = drivers::check(&gpu.name,channel)?.into_iter().map(|r|{
        json!({"version":r.version, "date":r.date, "size":r.size, "channel":format!("{:?}",r.branch)})
    }).collect::<Vec<_>>();
    Ok(
        json!({"adapter":gpu.name, "installed":hardware::driver_version().ok(), "releases":releases}),
    )
}

fn sources() -> Result<library::Sources> {
    // Respect the app's switches without starting the GUI updater.
    #[derive(Default, serde::Deserialize)]
    #[serde(default)]
    struct Saved {
        app: crate::preferences::Options,
    }
    let file = updater::data_dir()?.join("settings.json");
    match std::fs::read(file) {
        Ok(bytes) => Ok(serde_json::from_slice::<Saved>(&bytes)?.app.sources),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(e.into()),
    }
}

fn settings(args: &Value) -> Result<Value> {
    let game = catalog::games()
        .iter()
        .find(|g| args["game"] == g.id)
        .context("Unknown game. Use list_presets first.")?;
    let mut result = json!({"game":game.id,"title":game.title,"file_editing":game_settings::supports(&game.id),
        "nvidia":game.nvidia.as_ref().map(|n|n.results.iter().map(|r|json!({"gpu":r.gpu,"resolutions":r.resolutions()})).collect::<Vec<_>>()),
        "community":game.profiles.iter().map(|p|json!({"name":p.name,"status":p.status,"notes":p.notes})).collect::<Vec<_>>()});
    let rows = match (
        args.get("gpu"),
        args.get("resolution"),
        args.get("community"),
    ) {
        (None, None, None) => return Ok(result),
        (Some(gpu), Some(mode), None) => {
            let n = game.nvidia.as_ref().context("No NVIDIA references")?;
            let r = n
                .results
                .iter()
                .find(|r| gpu == &r.gpu)
                .context("Reference GPU unavailable")?;
            let rows = n.rows(r, mode.as_str().unwrap());
            ensure!(
                !rows.is_empty(),
                "Resolution unavailable for this reference"
            );
            result["observed"] = json!(n.observed);
            rows
        }
        (None, None, Some(name)) => game
            .profiles
            .iter()
            .find(|p| name == &p.name)
            .context("Unknown community preset")?
            .settings
            .clone(),
        _ => bail!("Specify gpu and resolution together, or community alone"),
    };
    let config = match game_settings::Config::open(&game.id, &rows) {
        Ok(config) => config,
        Err(_) => {
            result["local_status"] = json!("Settings are unavailable or incompatible");
            None
        }
    };
    result["settings"] = json!(rows.iter().enumerate().map(|(i,r)|{
        let mapping=config.as_ref().and_then(|c|c.mappings.get(i)).and_then(|v|v.as_ref());
        json!({"label":r.label,"recommended":(!r.unavailable).then_some(&r.value),"note":r.why,
            "current":mapping.map(|m|&m.current),"different":mapping.map(|m|m.changed())})
    }).collect::<Vec<_>>());
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalogue_queries_cannot_select_arbitrary_files() {
        let mut s = Session::default();
        for args in [
            json!({"game":"../../x"}),
            json!({"game":"cyberpunk-2077","path":"other"}),
        ] {
            assert!(call(&mut s, "game_settings", &args).is_err());
        }
        let rows = call(&mut s, "list_presets", &json!({"query":"Cyberpunk"})).unwrap();
        let game = &rows["items"][0]["game"];
        let options = call(&mut s, "game_settings", &json!({"game":game})).unwrap();
        assert!(options["nvidia"].is_array());
        assert!(call(&mut s, "game_settings", &json!({"game":game,"gpu":"fake"})).is_err());
        assert!(call(&mut s, "list_presets", &json!({"offset":-1})).is_err());
        assert!(call(&mut s, "review_profile", &json!({})).is_err());
        assert!(call(&mut s, "review_game", &json!({"game":game})).is_err());
        s.review = true;
        for bad in [
            json!({"game":game,"path":"x"}),
            json!({"game":game,"gpu":"unknown","resolution":"bogus"}),
            json!({"game":game,"community":"unknown"}),
        ] {
            assert!(call(&mut s, "review_game", &bad).is_err());
        }
    }

    #[test]
    fn pages_are_bounded_and_do_not_skip_the_extra_item() {
        let items = (0..81).map(Value::from);
        let mut offset = 0;
        let mut all = vec![];
        loop {
            let result = page(items.clone(), offset);
            let batch = result["items"].as_array().unwrap();
            assert!(batch.len() <= 40);
            all.extend(batch.iter().cloned());
            let Some(next) = result["next_offset"].as_u64() else {
                break;
            };
            offset = next as usize;
        }
        assert_eq!(all, items.collect::<Vec<_>>());
    }
}
