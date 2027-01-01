//! On-demand local chat. Data flows only on Ask. Model text is displayed
//! verbatim, never interpreted as a command, a link or a program to run.
use super::{App, theme::*};
use crate::widgets::*;
use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};
use std::{io::Read, thread, time::Duration};

#[derive(Default)]
pub(super) struct Panel {
    draft: String,
    reply: Option<Result<String>>,
    pending: Option<thread::JoinHandle<Result<String>>>,
    discovery: Option<thread::JoinHandle<Result<Vec<String>>>>,
    models: Vec<String>,
    discovery_error: Option<String>,
}

fn local_name(model: &str) -> bool {
    let name = model.trim().to_ascii_lowercase();
    !name.is_empty()
        && !name.ends_with(":cloud")
        && !name.ends_with("-cloud")
        && !name.contains("://")
        && !name.starts_with("ollama.com/")
}

fn installed(port: u16) -> Result<Vec<String>> {
    let request = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(4))
        .build()?
        .get(format!("http://127.0.0.1:{port}/api/tags"))
        .send()
        .context("Start Ollama on this PC to list models.")?
        .error_for_status()?;
    let body: Value = serde_json::from_reader(request.take(512 * 1024))?;
    let mut names: Vec<_> = body["models"]
        .as_array()
        .context("Unexpected Ollama reply.")?
        .iter()
        .filter(|model| model["remote_host"].is_null() && model["remote_model"].is_null())
        .filter_map(|model| model["name"].as_str())
        .filter(|name| local_name(name) && name.len() <= 128)
        .map(str::to_owned)
        .collect();
    names.sort_unstable();
    names.dedup();
    ensure!(
        !names.is_empty(),
        "No local models found. Download a model in Ollama first."
    );
    Ok(names)
}

fn ask(port: u16, model: &str, question: &str, stats: Value, mode: &str) -> Result<String> {
    ensure!(local_name(model), "Choose a local Ollama model.");
    let instructions = "You are VectorPanel's gaming assistant. Answer the player's question briefly. Measurements are a single snapshot. Null means unavailable. DLSS evaluation flags are driver feedback. Frame generation count is a target, not delivered frames. Distinguish measured data from hypotheses. You cannot change settings or perform actions. For controls, use Recording, Instant replay, Gallery, Game filters, Performance or Broadcast in Alt+Z.";
    let prompt = json!({"model":model,"stream":false,"think":false,"messages":[
        {"role":"system","content":instructions},
        {"role":"user","content":format!("Current readings: {stats}\nCapture mode: {mode}\nQuestion: {question}")}
    ],"options":{"num_predict":500}});
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(80))
        .build()?;
    let response = client
        .post(format!("http://127.0.0.1:{port}/api/chat"))
        .json(&prompt)
        .send()
        .context("Start Ollama on this PC and check the local model name.")?;
    let code = response.status();
    let mut body = Vec::new();
    response.take(256 * 1024 + 1).read_to_end(&mut body)?;
    ensure!(
        body.len() <= 256 * 1024,
        "The model response was too large."
    );
    let data: Value = serde_json::from_slice(&body)?;
    ensure!(
        code.is_success(),
        "Ollama returned {code}. {}",
        data["error"].as_str().unwrap_or("Check the model name.")
    );
    let text = data["message"]["content"].as_str().unwrap_or("").trim();
    ensure!(!text.is_empty(), "The model returned an empty answer.");
    Ok(text.to_owned())
}

impl App {
    pub(super) fn assistant_panel(&mut self, ui: &mut Ui) {
        let panel = &mut self.assistant;
        if let Some(job) = panel.pending.take_if(|job| job.is_finished()) {
            panel.reply = Some(
                job.join()
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("Assistant worker exited."))),
            );
        }
        ui.label(heading("Ask about performance", 17.));
        ui.label(note("Enter an installed local Ollama model. Ask sends the question, available HUD readings and capture mode to Ollama on this PC."));
        if let Some(worker) = panel.discovery.take_if(|w| w.is_finished()) {
            match worker
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Model discovery stopped.")))
            {
                Ok(names) => panel.models = names,
                Err(e) => panel.discovery_error = Some(format!("{e:#}")),
            }
        }
        let model = &mut self.driver.app.assistant_model;
        let mut chosen = false;
        ui.horizontal_wrapped(|ui| {
            if panel.discovery.is_some() {
                ui.spinner();
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            } else if regular(ui, "Find local models").clicked() {
                panel.models.clear();
                panel.discovery_error = None;
                panel.discovery = Some(thread::spawn(|| installed(11434)));
                ui.ctx().request_repaint();
            }
            if !panel.models.is_empty() {
                ComboBox::from_id_salt("assistant-models")
                    .width(150.)
                    .truncate()
                    .selected_text("Choose model")
                    .show_ui(ui, |ui| {
                        for name in &panel.models {
                            if ui.selectable_label(*model == *name, name).clicked() {
                                model.clone_from(name);
                                chosen = true;
                            }
                        }
                    });
            }
        });
        if let Some(error) = &panel.discovery_error {
            status(ui, error, Tone::Warning);
        }
        let model_edit = ui.add(
            TextEdit::singleline(model)
                .char_limit(128)
                .hint_text("Local model name")
                .desired_width(ui.available_width().min(330.)),
        );
        if model_edit.lost_focus() || chosen {
            self.driver.save_preferences();
        }
        if panel.pending.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Waiting for Ollama…");
            });
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        } else {
            ui.horizontal_wrapped(|ui| {
                for (title, text) in [
                    ("FPS", "What could be limiting my frame rate?"),
                    ("Temperatures", "Explain my current temperatures."),
                    ("Recording", "How can I reduce recording overhead?"),
                ] {
                    if flat(ui, title).clicked() {
                        panel.draft = text.to_owned();
                    }
                }
            });
            ui.add(
                TextEdit::multiline(&mut panel.draft)
                    .hint_text("Ask a question…")
                    .char_limit(1500)
                    .desired_width(ui.available_width())
                    .desired_rows(3),
            );
            let model = self.driver.app.assistant_model.trim().to_owned();
            let ready = !panel.draft.trim().is_empty() && local_name(&model);
            if ui
                .add_enabled_ui(ready, |ui| primary(ui, "Ask"))
                .inner
                .clicked()
            {
                let stats = self.performance.assistant_stats();
                let mode = match self.capture.mode() {
                    Some(crate::capture::Mode::Record) => "recording",
                    Some(crate::capture::Mode::Replay) => "instant replay",
                    Some(crate::capture::Mode::Both) => "recording and instant replay",
                    None => "idle",
                };
                let question = panel.draft.clone();
                panel.pending = Some(thread::spawn(move || {
                    ask(11434, &model, &question, stats, mode)
                }));
                panel.reply = None;
                ui.ctx().request_repaint();
            }
        }
        if let Some(result) = &panel.reply {
            rule(ui);
            match result {
                Ok(answer) => {
                    ui.add(Label::new(answer).wrap().selectable(true));
                }
                Err(e) => status(ui, &format!("{e:#}"), Tone::Error),
            }
            if flat(ui, "Clear").clicked() {
                panel.reply = None;
                panel.draft.clear();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    #[test]
    fn cloud_names_are_not_local_models() {
        assert!(local_name("qwen2.5:0.5b"));
        assert!(!local_name("Model:Cloud"));
        assert!(!local_name("gpt-oss:120b-cloud "));
        assert!(!local_name("https://example.com/model"));
    }

    #[test]
    #[ignore = "requires an isolated Ollama test service and an installed local model"]
    fn local_ollama_service() -> Result<()> {
        let port = std::env::var("VP_LOCAL_OLLAMA_PORT")?.parse()?;
        let name = std::env::var("VP_LOCAL_OLLAMA_MODEL")?;
        assert!(installed(port)?.contains(&name));
        let reply = ask(
            port,
            &name,
            "Give only the current FPS as a number.",
            json!({"fps":73}),
            "idle",
        )?;
        assert!(
            reply.contains("73"),
            "Expected the synthetic FPS in the reply. Received {reply:?}"
        );
        Ok(())
    }

    #[test]
    fn local_completion_sends_only_requested_measurements() -> Result<()> {
        let server = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = server.local_addr()?.port();
        let worker = thread::spawn(move || -> Result<()> {
            let (mut conn, _) = server.accept()?;
            conn.set_read_timeout(Some(Duration::from_secs(4)))?;
            let mut input = BufReader::new(&conn);
            let mut length = 0;
            for line in input.by_ref().lines() {
                let s = line?.to_lowercase();
                if s.is_empty() {
                    break;
                }
                if let Some(v) = s.strip_prefix("content-length: ") {
                    length = v.parse()?;
                }
            }
            let mut buf = vec![0; length];
            input.read_exact(&mut buf)?;
            let request: Value = serde_json::from_slice(&buf)?;
            assert_eq!(request["stream"], false);
            assert!(
                request["messages"][1]["content"]
                    .as_str()
                    .unwrap()
                    .contains("gpu_temp_c")
            );
            let body = r#"{"message":{"content":"Sample answer"}}"#;
            write!(
                conn,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )?;
            Ok(())
        });
        let result = ask(port, "local", "Test", json!({"gpu_temp_c":67}), "idle")?;
        assert_eq!(result, "Sample answer");
        worker.join().unwrap()?;
        Ok(())
    }
}
