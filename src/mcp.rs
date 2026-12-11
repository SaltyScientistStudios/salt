//! MCP server over stdio (newline-delimited JSON-RPC 2.0).
//!
//! Tools let an assistant write a song, hear it in the live player (which
//! keeps looping and swaps in edits at the next bar), and export it as a WAV.
//! Stdout carries only protocol messages; diagnostics go to stderr.

use crate::driver;
use crate::game::{GameMusic, When};
use crate::live::LivePlayer;
use crate::music::{self, Scale, Wave};
use crate::setup::expand_home;
use crate::web;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const PROTOCOL_VERSION: &str = "2025-06-18";

pub const INSTRUCTIONS: &str = "Salt is a small music language. First, call setup_samples: if samples are not set up yet, tell the user what it found \
(Logic Pro or GarageBand libraries, Ableton Live and Decent Sampler instruments, the free libraries salt can download, their own samples) and ask which to use; download only with their OK. \
For music a game plays live (salt::realtime::Player) use only instruments instrument_catalog marks [ships]; the rest is for music rendered to WAV. \
Call salt_reference once to learn the syntax, and song_examples for a complete song in the genre you are writing. \
When the user describes a song in words (a mood, a scene, a game, a reference), call plan_song with their words first: \
it turns them into a brief (a block at the top of the song that check_song and analyze_song check the song against); \
show the user the brief before writing notes. \
compose_song writes a whole song in a genre or a mix of genres by part (about a hundred, from thrash metal to bossa nova): \
a starting point to edit, or music right away. \
Use play_song to hear a song: it keeps looping in the live player (a web page with a play button, URL in the result), \
and calling play_song again with an edited song swaps it in at the next bar without stopping. \
Prefer passing `path` to a .slt file (with `source` to write it) so the song lives in the user's project and they can edit it too. \
When the user is happy, call render_song with no source to export exactly what is playing as a WAV \
(loop: true for seamless background music, false for a version with a natural ending). \
For music a game drives (sections it switches between, `layer N` parts that come in as the intensity rises, stingers), \
game_music plays the song the way the game will: set the intensity, switch sections and fire stingers to hear the transitions, \
then export_song writes the per-section, per-layer stems and song.json the game loads.";

struct Server {
    player: Option<Arc<LivePlayer>>,
    url: Option<String>,
    /// The game music player (game_music), with its own audio output.
    game: Option<GameMusic>,
}

/// The name game_music loads its song under.
const GAME_SONG: &str = "song";

pub fn serve() -> i32 {
    let mut server = Server { player: None, url: None, game: None };
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let reply = json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("Parse error: {}", e)}});
                let _ = writeln!(stdout, "{}", reply);
                let _ = stdout.flush();
                continue;
            }
        };
        let replies: Vec<Value> = match message {
            Value::Array(batch) => batch.into_iter().filter_map(|m| server.handle(m)).collect(),
            single => server.handle(single).into_iter().collect(),
        };
        for reply in replies {
            let _ = writeln!(stdout, "{}", reply);
        }
        let _ = stdout.flush();
    }
    0
}

impl Server {
    fn handle(&mut self, message: Value) -> Option<Value> {
        let id = message.get("id").cloned();
        let method = message.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = message.get("params").cloned().unwrap_or(json!({}));
        let id = id?; // notifications get no reply

        let result = match method {
            "initialize" => Ok(json!({
                "protocolVersion": params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or(PROTOCOL_VERSION),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "salt", "title": "Salt music language", "version": env!("CARGO_PKG_VERSION")},
                "instructions": INSTRUCTIONS,
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tool_list()})),
            "tools/call" => {
                let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                // A bug in one tool call (a damaged sample file, say) must not end the session.
                let outcome =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.call_tool(name, &args))).unwrap_or_else(|panic| {
                        Err(format!(
                            "salt hit an internal error: {}. Please report it at {}/issues",
                            panic_text(&panic),
                            env!("CARGO_PKG_REPOSITORY")
                        ))
                    });
                Ok(match outcome {
                    Ok(text) => json!({"content": [{"type": "text", "text": text}], "isError": false}),
                    Err(text) => json!({"content": [{"type": "text", "text": text}], "isError": true}),
                })
            }
            "resources/list" => Ok(json!({"resources": []})),
            "prompts/list" => Ok(json!({"prompts": []})),
            _ => Err(json!({"code": -32601, "message": format!("Method not found: {}", method)})),
        };
        Some(match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
        })
    }

    fn player(&mut self) -> Result<Arc<LivePlayer>, String> {
        if let Some(p) = &self.player {
            return Ok(p.clone());
        }
        let player = LivePlayer::start()?;
        player.watch();
        self.url = web::serve(player.clone(), None).ok();
        self.player = Some(player.clone());
        Ok(player)
    }

    fn call_tool(&mut self, name: &str, args: &Value) -> Result<String, String> {
        match name {
            "salt_reference" => Ok(reference()),
            "song_examples" => examples(args),
            "plan_song" => {
                let words = args.get("words").and_then(|v| v.as_str()).unwrap_or("").trim();
                if words.is_empty() {
                    return Err("Pass `words`: the user's description of the song, as they said it.".to_string());
                }
                Ok(crate::brief::plan(words))
            }
            "find_instruments" => {
                let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let extra: Vec<PathBuf> = args
                    .get("folders")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|f| f.as_str()).map(|f| absolute(Path::new(f))).collect())
                    .unwrap_or_default();
                let found = crate::sampler::find_instruments(&extra, query);
                if found.is_empty() && !query.is_empty() {
                    Ok(format!(
                        "No instruments match '{}'. Try a shorter or more general word (piano, string, flute, kit), or call find_instruments without a query to list them all.",
                        query
                    ))
                } else if found.is_empty() {
                    Ok("No .exs, .sfz, .sf2, .dspreset or Ableton instruments found in Logic's and Ableton's folders, ~/Music/Samples, ~/Samples, ~/Documents/soundfonts or the given folders. A folder of samples named by note (Piano C4.wav) also works with `instrument`.".to_string())
                } else {
                    Ok(format!(
                        "{} instrument file(s). Use one with: instrument name = \"<path>\"  (or drumkit \"<path>\" for a General MIDI drum kit)\n{}",
                        found.len(),
                        found.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n")
                    ))
                }
            }
            "check_song" => {
                let (source, path) = song_input(args, false)?;
                let compiled = driver::compile_with(&source, base_dir(&path), false, file_label(&path), use_samples(args));
                let mut text = describe(&compiled, None);
                if let (true, Some(brief)) = (compiled.ok(), &compiled.brief) {
                    text.push('\n');
                    text.push_str(&crate::brief::report(brief, &compiled.song, &source, None));
                }
                Ok(text)
            }
            "analyze_song" => {
                let (source, path) = song_input(args, false)?;
                let compiled = driver::compile_with(&source, base_dir(&path), false, file_label(&path), use_samples(args));
                if !compiled.ok() {
                    return Ok(describe(&compiled, None));
                }
                let rendered = compiled.song.render(music::DEFAULT_SAMPLE_RATE, false);
                let mut report = match &compiled.brief {
                    Some(brief) => format!("{}\n", crate::brief::report(brief, &compiled.song, &source, Some(&rendered))),
                    None => String::new(),
                };
                report.push_str(&crate::analysis::analyze(&compiled.song, Some(&rendered)));
                let levels = crate::analysis::part_levels(&compiled.song);
                report.push('\n');
                report.push_str(&crate::analysis::balance_report(&compiled.song, &levels));
                if !compiled.warnings.is_empty() {
                    report.push_str("\nCOMPILER NOTES\n");
                    for w in &compiled.warnings {
                        report.push_str(&format!("  {}\n", w));
                    }
                }
                Ok(report)
            }
            "show_notes" => {
                let (source, path) = song_input(args, false)?;
                let compiled = driver::compile_with(&source, base_dir(&path), false, file_label(&path), use_samples(args));
                if !compiled.ok() {
                    return Ok(describe(&compiled, None));
                }
                let section = args.get("section").and_then(|v| v.as_str()).ok_or("Which `section`?")?;
                // A bar number may come as 2 or 2.0; anything else is said, not ignored.
                let bar = |k: &str| match args.get(k).filter(|v| !v.is_null()) {
                    None => Ok(None),
                    Some(v) => v
                        .as_f64()
                        .filter(|b| b.fract() == 0.0 && (0.0..=1e6).contains(b))
                        .map(|b| Some(b as usize))
                        .ok_or_else(|| format!("`{}` is a bar number (1, 2, ...), not {}", k, v)),
                };
                let from = bar("from_bar")?.unwrap_or(1);
                let to = bar("to_bar")?;
                crate::analysis::show_notes(&compiled.song, section, from, to)
            }
            "mix_levels" => {
                let (source, path) = song_input(args, false)?;
                let compiled = driver::compile_with(&source, base_dir(&path), false, file_label(&path), use_samples(args));
                if !compiled.ok() {
                    return Ok(describe(&compiled, None));
                }
                let levels = crate::analysis::part_levels(&compiled.song);
                Ok(format!("{}\n{}", crate::analysis::levels_table(&levels), crate::analysis::balance_report(&compiled.song, &levels)))
            }
            "check_tuning" => {
                let path = args.get("path").and_then(|v| v.as_str()).ok_or("Pass the instrument file as `path`")?;
                crate::analysis::check_tuning(&absolute(&expand_home(path)))
            }
            "instrument_catalog" => Ok(crate::analysis::catalog()),
            "setup_samples" => {
                let sources: Vec<String> = args
                    .get("sources")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                match args.get("action").and_then(|v| v.as_str()).unwrap_or("status") {
                    "status" => Ok(crate::setup::status()),
                    "choose" | "download" if sources.is_empty() => {
                        Err("Name the sources in `sources`, e.g. [\"shippable\"]; action \"status\" lists them.".into())
                    }
                    "choose" => crate::setup::choose(&sources),
                    "download" => crate::setup::download(&sources),
                    "map" => crate::soundmap::make(args.get("path").and_then(|v| v.as_str()), &|_, _| {}),
                    "soundfont" => match args.get("path").and_then(|v| v.as_str()) {
                        Some(path) => crate::setup::link_soundfont(path),
                        None => Err("Pass the SoundFont as `path` (a .sf2 or .sf3 file), or \"none\" to unlink it".into()),
                    },
                    other => Err(format!("Unknown action '{}': use status, choose, download, map or soundfont", other)),
                }
            }
            "play_song" => self.play_song(args),
            "control_player" => self.control_player(args),
            "player_status" => Ok(match self.player.clone() {
                Some(player) => self.status_text(&player),
                None => "Nothing is playing: the live player starts with play_song.".to_string(),
            }),
            "render_song" => self.render_song(args),
            "game_music" => self.game_music(args),
            "export_song" => export_song(args),
            "export_midi" => export_midi(args),
            "import_midi" => import_midi(args),
            "compose_song" => compose_song(args),
            "listen_audio" => listen_audio(args),
            "record_melody" => self.record_melody(args),
            _ => Err(format!("Unknown tool: {}", name)),
        }
    }

    fn play_song(&mut self, args: &Value) -> Result<String, String> {
        let (source, path) = song_input(args, true)?;
        // Check first, so a broken song does not start the audio device for nothing.
        let compiled = driver::compile_with(&source, base_dir(&path), false, file_label(&path), use_samples(args));
        if !compiled.ok() {
            let still = if self.player.is_some() { " The previous version keeps playing." } else { "" };
            return Err(format!("{}{}", describe(&compiled, None), still));
        }
        let player = self.player()?;
        self.quiet_game();
        player.set_use_samples(use_samples(args));
        let immediately = args.get("immediately").and_then(|v| v.as_bool()).unwrap_or(false);
        let compiled = player.load(&source, path.as_deref(), immediately);
        if let Some(section) = args.get("from_section").and_then(|v| v.as_str()) {
            if !player.seek_section(section) {
                return Err(format!("No section named '{}' in the arrangement", section));
            }
        }
        player.play();
        let info = player.info();
        let mut text = format!(
            "Playing version {} (looping{}).\nPlayer page: {}\n\n{}",
            info.version,
            if info.version > 1 && !immediately { "; this edit swaps in at the next bar" } else { "" },
            self.url.clone().unwrap_or_else(|| "unavailable".into()),
            describe(&compiled, None)
        );
        if let Some(p) = &path {
            text.push_str(&format!("\nWatching {} for edits.", p.display()));
        }
        Ok(text)
    }

    /// Ask the person to hum or sing on the player page, wait for the take, and write it
    /// down as notes.
    fn record_melody(&mut self, args: &Value) -> Result<String, String> {
        let player = self.player()?;
        let url = self.url.clone().ok_or("The player page could not start, so there is nowhere to record")?;
        let play_along = args.get("play_along").and_then(|v| v.as_bool()).unwrap_or(false);
        // Check where the take goes before asking for it, so a bad name does not cost a take.
        let overwrite = args.get("overwrite").and_then(|v| v.as_bool()) == Some(true);
        let chosen = match args.get("save_audio").and_then(|v| v.as_str()) {
            Some(p) => {
                let p = absolute(&expand_home(p));
                if p.extension().and_then(|e| e.to_str()) != Some("wav") {
                    return Err(format!("`save_audio` must be a .wav file, not {}", p.display()));
                }
                web::not_a_link(&p)?;
                if p.exists() && !overwrite {
                    return Err(format!("{} exists: pass overwrite: true to replace it, or choose another name", p.display()));
                }
                Some(p)
            }
            None => None,
        };
        let bpm = match args.get("bpm").and_then(|v| v.as_f64()) {
            Some(b) if !(20.0..=400.0).contains(&b) => return Err(format!("`bpm` must be between 20 and 400, not {}", b)),
            b => b,
        };
        let take = if args.get("use_last").and_then(|v| v.as_bool()) == Some(true) {
            web::RECORDER.latest().ok_or(format!("Nothing has been recorded yet: the person records on {}", url))?
        } else {
            if play_along {
                if player.info().source.trim().is_empty() {
                    return Err("play_along needs a song in the player: play_song it first".into());
                }
                player.stop();
                if let Some(section) = args.get("from_section").and_then(|v| v.as_str()) {
                    if !player.seek_section(section) {
                        return Err(format!("No section named '{}' in the arrangement", section));
                    }
                } else if let Some(t) = args.get("from").and_then(|v| v.as_f64()) {
                    player.seek(t.max(0.0));
                }
            }
            let prompt = args.get("prompt").and_then(|v| v.as_str()).unwrap_or("Hum or sing the melody");
            let id = web::RECORDER.ask(prompt, play_along);
            let opened = if web::RECORDER.page_open() { false } else { open_in_browser(&url) };
            let wait = args.get("wait").and_then(|v| v.as_f64()).unwrap_or(150.0).clamp(5.0, 600.0);
            match web::RECORDER.wait(id, std::time::Duration::from_secs_f64(wait)) {
                Some(take) => take,
                None => {
                    return Ok(format!(
                        "No take yet after {:.0} s. The player page ({}{}) shows the request with a Record button. \
                         Call record_melody again to keep waiting, or with use_last: true once the person says they recorded.",
                        wait,
                        url,
                        if opened { ", opened in the browser" } else { "" }
                    ))
                }
            }
        };

        // Keep the audio, so listen_audio can hear it again.
        let audio_path = match chosen {
            Some(p) => {
                web::write_take(&take, &p, overwrite)?;
                p
            }
            None => {
                let p = web::takes_folder()?.join(format!("take-{}.wav", take.id));
                // The same take collected twice (use_last) is already there.
                if !p.exists() {
                    web::write_take(&take, &p, false)?;
                }
                p
            }
        };

        let seconds = take.samples.len() as f64 / take.rate as f64;
        let bpm = bpm.or_else(|| take.song_position.and_then(|_| song_tempo(&player.info().source)));
        let failed = |e: String| format!("{} (the take, {:.1} s, is at {})", e, seconds, audio_path.display());
        let mut heard = match (take.song_position, bpm) {
            (Some(at), Some(bpm)) => crate::listen::melody_on_grid(&take.samples, take.rate, bpm, -at),
            _ => crate::listen::melody(&take.samples, take.rate, bpm),
        }
        .map_err(failed)?;
        // Sung along: move the take onto the song's pitches and beats, since people hum
        // in the key and octave that suits their voice, a little ahead or behind.
        let mut fitted = String::new();
        if let (Some(at), Some(bpm)) = (take.song_position, bpm) {
            let from = (at - 1.0).max(0.0);
            let fit = player
                .audio(from, at - from + seconds + 1.0)
                .and_then(|(l, r, sr)| crate::listen::fit_to_mix(&heard, at - from, &l, &r, sr));
            match fit {
                Some(fit) if fit.sure() => {
                    heard = crate::listen::melody_on_grid(&take.samples, take.rate, bpm, -(at + fit.lag)).map_err(failed)?.shifted(fit.shift);
                    fitted = format!(
                        "Fitted to the song: {}, and {:.2} s {} (the notes the song plays at those moments).\n",
                        moved_by(fit.shift),
                        fit.lag.abs(),
                        if fit.lag >= 0.0 { "later" } else { "earlier" }
                    );
                }
                Some(fit) => {
                    fitted = format!(
                        "Not fitted to the song: no shift clearly matched it (the best, {}, only just beat the next), so the notes are as sung.\n",
                        moved_by(fit.shift)
                    )
                }
                None => {}
            }
        }
        let instrument = args.get("instrument").and_then(|v| v.as_str()).unwrap_or("ship_piano");
        let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("hummed");
        let sketch = heard.to_salt(title, instrument);
        let mut text = format!("Take {}: {:.1} s, saved at {}.\n", take.id, seconds, audio_path.display());
        if let Some(at) = take.song_position {
            text.push_str(&format!(
                "Recorded along with the song from {:.2} s: bars count from the song's bar 1, so the notes line up with it.\n",
                at
            ));
        }
        text.push_str(&fitted);
        text.push_str(&heard.report());
        match args.get("output").and_then(|v| v.as_str()) {
            Some(out) => {
                let out = absolute(&expand_home(out));
                if out.extension().and_then(|e| e.to_str()) != Some("slt") {
                    return Err(format!("`output` must be a .slt file, not {}", out.display()));
                }
                web::not_a_link(&out)?;
                if out.exists() && !overwrite {
                    return Err(format!("{} exists: pass overwrite: true to replace it, or choose another name", out.display()));
                }
                web::write_file(&out, sketch.as_bytes(), overwrite)?;
                text.push_str(&format!("\nWrote the melody to {} (play_song with that path plays it).", out.display()));
            }
            None => text.push_str(&format!("\nSKETCH (pass `output` to save it as a .slt file)\n{}", sketch)),
        }
        Ok(text)
    }

    fn control_player(&mut self, args: &Value) -> Result<String, String> {
        let player = self.player.clone().ok_or("The player is not running yet. Call play_song first.")?;
        let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
        if matches!(action, "resume" | "play" | "restart" | "seek") {
            self.quiet_game();
        }
        match action {
            "stop" | "pause" => player.stop(),
            "resume" | "play" => player.play(),
            "restart" => {
                player.restart();
                player.play();
            }
            "seek" => {
                let section = args.get("section").and_then(|v| v.as_str()).ok_or("seek needs a `section`")?;
                if !player.seek_section(section) {
                    return Err(format!("No section named '{}' in the arrangement", section));
                }
                player.play();
            }
            "volume" => {
                let v = args.get("volume").and_then(|v| v.as_f64()).ok_or("volume needs a `volume` (0-2)")?;
                player.set_volume(v as f32);
            }
            other => return Err(format!("Unknown action '{}': use stop, resume, restart, seek or volume", other)),
        }
        Ok(self.status_text(&player))
    }

    fn status_text(&self, player: &LivePlayer) -> String {
        let s = player.status();
        let mut text = format!(
            "{} at {:.1}s of {:.1}s{} (version {}).\nPlayer page: {}",
            if s.playing { "Playing" } else { "Stopped" },
            s.position,
            s.duration,
            s.section.map(|n| format!(", section '{}'", n)).unwrap_or_default(),
            s.info.version,
            self.url.clone().unwrap_or_else(|| "unavailable".into()),
        );
        if let Some(p) = &s.info.path {
            text.push_str(&format!("\nFile: {}", p.display()));
        }
        if !s.info.errors.is_empty() {
            text.push_str(&format!("\n\nThe latest edit has errors and was not applied:\n{}", s.info.errors.join("\n\n")));
        }
        text
    }

    fn render_song(&mut self, args: &Value) -> Result<String, String> {
        let has_input = args.get("source").is_some() || args.get("path").is_some();
        let (source, path) = if has_input {
            song_input(args, true)?
        } else {
            let player = self.player.clone().ok_or("Nothing is loaded. Pass `source` or `path`, or call play_song first.")?;
            let info = player.info();
            if info.version == 0 {
                return Err("Nothing is loaded. Pass `source` or `path`.".into());
            }
            if !info.errors.is_empty() {
                return Err("The latest edit has errors, so what is playing is an older version. Fix the errors or pass `source`/`path` explicitly.".into());
            }
            (info.source, info.path)
        };
        let output = args
            .get("output")
            .and_then(|v| v.as_str())
            .map(|o| absolute(&expand_home(o)))
            .or_else(|| path.as_ref().map(|p| p.with_extension("wav")))
            .ok_or("Pass `output`: where to write the .wav file")?;
        driver::wav_output(&output)?;
        web::not_a_link(&output)?;
        // Replace a WAV this server rendered, and any other only when asked to.
        let overwrite = args.get("overwrite").and_then(|v| v.as_bool()) == Some(true);
        if std::fs::symlink_metadata(&output).is_ok() && !overwrite && !rendered_here(&output) {
            return Err(format!(
                "{} exists and was not rendered in this session: pass overwrite: true to replace it, or choose another `output`",
                output.display()
            ));
        }
        let looping = args.get("loop").and_then(|v| v.as_bool()).unwrap_or(false);
        let rate = driver::sample_rate(args.get("sample_rate").and_then(|v| v.as_u64()).unwrap_or(music::DEFAULT_SAMPLE_RATE as u64))?;

        let compiled = driver::compile_with(&source, base_dir(&path), false, file_label(&path), use_samples(args));
        if !compiled.ok() {
            return Err(describe(&compiled, None));
        }
        let (sections, layer) = render_choice(&compiled.song, args)?;
        let part = match (&sections, layer) {
            (None, None) => String::new(),
            (Some(list), None) => format!("; sections {}", list.join(", ")),
            (None, Some(l)) => format!("; only the parts in layer {}", l),
            (Some(list), Some(l)) => format!("; sections {}, only the parts in layer {}", list.join(", "), l),
        };
        let options = music::RenderOptions { seamless_loop: looping, sections, layer, ..music::RenderOptions::default() };
        let rendered = compiled.song.render_with(rate, &options);
        music::write_wav(&rendered, &output)?;
        if !rendered_here(&output) {
            RENDERED.lock().unwrap_or_else(|e| e.into_inner()).push(output.clone());
        }
        Ok(format!(
            "Wrote {} ({:.2}s, {} Hz {}, {}{}).\n\n{}",
            output.display(),
            rendered.duration_seconds(),
            rate,
            if rendered.channels() == 2 { "stereo" } else { "mono" },
            if looping { "seamless loop: the end flows straight into the start" } else { "plays once with a natural ending" },
            part,
            describe(&compiled, Some(&rendered))
        ))
    }

    /// Silence the game music player (the live player is about to play).
    fn quiet_game(&self) {
        if let Some(game) = &self.game {
            game.stop(0.2);
        }
    }

    fn game_music(&mut self, args: &Value) -> Result<String, String> {
        let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("status");
        if action == "load" {
            return self.game_load(args);
        }
        let game = self.game.clone().ok_or("No song is loaded as game music yet. Call game_music with action \"load\" first.")?;
        let section = || args.get("section").and_then(|v| v.as_str()).ok_or_else(|| format!("{} needs a `section`", action));
        let fade = args.get("fade").and_then(|v| v.as_f64());
        match action {
            "status" => {}
            "intensity" => {
                let value = number(args, "value")?.ok_or("intensity needs a `value` from 0 to 9")?;
                if !(0.0..=9.0).contains(&value) {
                    return Err(format!("The intensity goes from 0 to 9, not {}", value));
                }
                game.set_intensity(value as f32, fade.unwrap_or(2.0) as f32);
            }
            "param" => {
                let name =
                    args.get("param").and_then(|v| v.as_str()).ok_or("param needs a `param` (its name) and a `value` from 0 to 1")?;
                let value = number(args, "value")?.ok_or("param needs a `value` from 0 to 1")?;
                if !(0.0..=1.0).contains(&value) {
                    return Err(format!("A parameter goes from 0 to 1, not {}", value));
                }
                game.set_param(name, value as f32, fade.unwrap_or(0.5) as f32).map_err(plain)?;
            }
            "go_to" => game.go_to(section()?, when(args, When::NextBar)?, fade.unwrap_or(0.0) as f32).map_err(plain)?,
            "then" => game.then(section()?).map_err(plain)?,
            "stinger" => game.stinger(section()?, when(args, When::NextBeat)?).map_err(plain)?,
            "event" => {
                let name =
                    args.get("event").and_then(|v| v.as_str()).ok_or("event needs an `event` (its name, declared with `event name`)")?;
                game.trigger(name).map_err(plain)?;
                // Long enough for the input latency: what the rules did is in the reply.
                std::thread::sleep(std::time::Duration::from_millis(120));
            }
            "volume" => {
                let value = number(args, "value")?.ok_or("volume needs a `value` from 0 to 2")?;
                if !(0.0..=2.0).contains(&value) {
                    return Err(format!("The volume goes from 0 to 2, not {}", value));
                }
                game.set_volume(value as f32);
            }
            "stop" => game.stop(fade.unwrap_or(1.5) as f32),
            "play" => {
                if let Some(player) = &self.player {
                    player.stop();
                }
                game.play(GAME_SONG)?;
            }
            other => {
                return Err(format!(
                    "Unknown action '{}': use load, intensity, param, event, go_to, then, stinger, volume, stop, play or status",
                    other
                ))
            }
        }
        Ok(game_status(&game, action))
    }

    fn game_load(&mut self, args: &Value) -> Result<String, String> {
        let (source, path) = song_input(args, true)?;
        let samples = use_samples(args);
        let compiled = driver::compile_with(&source, base_dir(&path), false, file_label(&path), samples);
        if !compiled.ok() {
            let still = if self.game.is_some() { " The previous version keeps playing." } else { "" };
            return Err(format!("{}{}", describe(&compiled, None), still));
        }
        let intensity = number(args, "value")?;
        if let Some(v) = intensity {
            if !(0.0..=9.0).contains(&v) {
                return Err(format!("The intensity goes from 0 to 9, not {}", v));
            }
        }
        let game = match &self.game {
            Some(g) => g.clone(),
            None => {
                let g = start_game_output()?;
                self.game = Some(g.clone());
                g
            }
        };
        let info = game.load_song_with(GAME_SONG, &source, base_dir(&path), samples)?;
        if !game.wait_until_ready(GAME_SONG, std::time::Duration::from_secs(300)) {
            return Err("The song is still rendering after 5 minutes; call game_music with action \"play\" once it is ready.".into());
        }
        if let Some(player) = &self.player {
            player.stop();
        }
        if let Some(v) = intensity {
            game.set_intensity(v as f32, 0.005);
        }
        game.play(GAME_SONG)?;
        let mut text = format!(
            "Playing {} as game music: it follows the song's `play` order and starts over at the end, \
until go_to holds one section. Parts in `layer N` play once the intensity is N or more.\n\nSections:\n",
            path.as_ref().and_then(|p| p.file_name()).map_or("the song".to_string(), |n| n.to_string_lossy().to_string())
        );
        for s in &info.sections {
            let layers: Vec<String> = s.layers.iter().map(|l| l.to_string()).collect();
            text.push_str(&format!("  {:<16} {:>3} bars  {:>5.1}s  layers {}\n", s.name, s.bars, s.seconds, layers.join(",")));
        }
        text.push_str(&format!("Order: {}\n", info.order.join(" ")));
        if !info.params.is_empty() {
            let params: Vec<String> = info.params.iter().map(|p| format!("{} (starts at {})", p.name, p.default)).collect();
            text.push_str(&format!("Parameters (set them with action \"param\"): {}\n", params.join(", ")));
        }
        if !info.warnings.is_empty() {
            text.push_str(&format!("Warnings:\n- {}\n", info.warnings.join("\n- ")));
        }
        text.push('\n');
        text.push_str(&game_status(&game, "load"));
        Ok(text)
    }
}

/// Which sections and layer render_song renders (None: all of them), checked against the song.
fn render_choice(song: &music::MusicEngine, args: &Value) -> Result<(Option<Vec<String>>, Option<u8>), String> {
    let top: Vec<String> =
        song.section_order.iter().filter(|n| song.sections.get(*n).is_some_and(|s| s.parent.is_none())).cloned().collect();
    let sections = match args.get("sections") {
        None | Some(Value::Null) => None,
        Some(Value::Array(list)) if !list.is_empty() => {
            let mut names = Vec::new();
            for v in list {
                let name = v.as_str().ok_or("`sections` is a list of section names")?;
                if !top.iter().any(|t| t == name) {
                    return Err(format!("No section named '{}'. The song's sections: {}", name, top.join(", ")));
                }
                names.push(name.to_string());
            }
            Some(names)
        }
        Some(_) => return Err("`sections` is a list of section names, e.g. [\"verse\", \"chorus\"]".into()),
    };
    let layer = match number(args, "layer")? {
        None => None,
        Some(l) if l.fract() == 0.0 && (0.0..=9.0).contains(&l) => Some(l as u8),
        Some(l) => return Err(format!("`layer` is a whole number from 0 to 9, not {}", l)),
    };
    if let Some(l) = layer {
        let playing = sections.clone().unwrap_or_else(|| song.arrangement());
        let mut used: Vec<u8> = playing.iter().flat_map(|s| song.section_layers(s)).collect();
        used.sort();
        used.dedup();
        if !used.contains(&l) {
            let used: Vec<String> = used.iter().map(|u| u.to_string()).collect();
            return Err(format!("No part plays in layer {} there; the layers used are {}", l, used.join(", ")));
        }
    }
    Ok((sections, layer))
}

/// A number argument: None when absent, an error when it is not a number.
fn number(args: &Value, key: &str) -> Result<Option<f64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_f64().filter(|x| x.is_finite()).map(Some).ok_or_else(|| format!("`{}` must be a number, not {}", key, v)),
    }
}

/// A GameMusic error without the name game_music loads every song under.
fn plain(error: String) -> String {
    error.replace(&format!("Song '{}' has", GAME_SONG), "The song has")
}

/// The `when` argument of game_music.
fn when(args: &Value, default: When) -> Result<When, String> {
    match args.get("when").and_then(|v| v.as_str()) {
        None => Ok(default),
        Some("now") => Ok(When::Now),
        Some("beat") => Ok(When::NextBeat),
        Some("bar") => Ok(When::NextBar),
        Some("end") => Ok(When::SectionEnd),
        Some(other) => Err(format!("`when` is now, beat, bar or end, not '{}'", other)),
    }
}

fn game_status(game: &GameMusic, action: &str) -> String {
    let s = game.status();
    let now = match (&s.section, s.playing) {
        (Some(section), true) => format!("Playing section '{}', bar {} beat {}", section, s.bar, s.beat),
        _ => "Stopped".to_string(),
    };
    let note = match action {
        "go_to" => " The switch happens at the moment `when` names; the section then repeats until the next go_to.",
        "then" => " It plays when the current section ends.",
        "stinger" => " The stinger plays once on top of the music.",
        "intensity" => " The layers fade to the new intensity over `fade` seconds (default 2).",
        "param" => " The parameter glides there over `fade` seconds (default 0.5).",
        "stop" => " It fades out over `fade` seconds (default 1.5); play starts it again.",
        _ => "",
    };
    let params: Vec<String> = s.params.iter().map(|(name, value)| format!("{} {:.2}", name, value)).collect();
    let params = if params.is_empty() { String::new() } else { format!(", parameters: {}", params.join(", ")) };
    let mut text = format!("{}, intensity {}{}.{}", now, s.intensity, params, note);
    // The rules: counters, the cues sent and what the rules did since the last call.
    if !s.counters.is_empty() {
        let counters: Vec<String> = s.counters.iter().map(|(n, v)| format!("{} {}", n, v)).collect();
        text.push_str(&format!("\nCounters: {}.", counters.join(", ")));
    }
    if let Some(error) = &s.rules_error {
        text.push_str(&format!("\n{}.", error));
    }
    let cues: Vec<String> =
        game.take_cues().iter().map(|c| format!("{} ({} bar {})", c.name, c.section.as_deref().unwrap_or("-"), c.bar)).collect();
    if !cues.is_empty() {
        text.push_str(&format!("\nCues sent: {}.", cues.join(", ")));
    }
    let trace = game.take_trace();
    if !trace.is_empty() {
        text.push_str("\nThe rules did:");
        for t in trace.iter().rev().take(12).rev() {
            let outcome = if t.outcome == "done" { String::new() } else { format!(" ({})", t.outcome) };
            text.push_str(&format!("\n  line {}: {} [{}]{}", t.line, t.what, t.cause, outcome));
        }
    }
    text
}

/// The game music player with an audio output of its own, kept open for the life of the server.
fn start_game_output() -> Result<GameMusic, String> {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<GameMusic, String>>();
    std::thread::Builder::new()
        .name("salt-game-audio".into())
        .spawn(move || match open_game_stream() {
            Ok((stream, music)) => {
                let _ = ready_tx.send(Ok(music));
                let _keep = stream;
                loop {
                    std::thread::park();
                }
            }
            Err(e) => {
                let _ = ready_tx.send(Err(e));
            }
        })
        .map_err(|e| e.to_string())?;
    ready_rx.recv_timeout(std::time::Duration::from_secs(10)).map_err(|_| "Timed out opening the audio device".to_string())?
}

fn open_game_stream() -> Result<(cpal::Stream, GameMusic), String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let device = cpal::default_host().default_output_device().ok_or("No audio output device available")?;
    let config = device.default_output_config().map_err(|e| format!("No usable audio output config: {}", e))?;
    if config.sample_format() != cpal::SampleFormat::F32 {
        return Err(format!("Audio device uses {:?} samples; only f32 output is supported", config.sample_format()));
    }
    let channels = config.channels() as usize;
    let music = GameMusic::new(config.sample_rate().0);
    let audio = music.clone();
    let stream = device
        .build_output_stream(
            &config.into(),
            move |out: &mut [f32], _: &cpal::OutputCallbackInfo| audio.fill(out, channels),
            |e| eprintln!("Audio error: {}", e),
            None,
        )
        .map_err(|e| format!("Failed to open audio stream: {}", e))?;
    stream.play().map_err(|e| format!("Failed to start audio: {}", e))?;
    Ok((stream, music))
}

/// The WAV files render_song wrote while this server runs, which it may write again.
static RENDERED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

fn rendered_here(path: &Path) -> bool {
    RENDERED.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|p| p == path)
}

/// Write a song as a game ships it: one WAV per section and layer plus song.json.
fn export_song(args: &Value) -> Result<String, String> {
    let (source, path) = song_input(args, true)?;
    let dir = args
        .get("output")
        .and_then(|v| v.as_str())
        .map(|o| absolute(&expand_home(o)))
        .or_else(|| path.as_ref().map(|p| p.with_extension("")))
        .ok_or("Pass `output`: the folder to write the stems and song.json into")?;
    if dir.is_file() {
        return Err(format!("{} is a file; `output` is the folder to write into", dir.display()));
    }
    // Write over an earlier export, never over someone else's song.json.
    let manifest = dir.join("song.json");
    if manifest.exists() && !crate::game::salt_wrote_manifest(&manifest) {
        return Err(format!("{} holds a song.json that salt did not write; choose another `output` folder", dir.display()));
    }
    let rate = driver::sample_rate(args.get("sample_rate").and_then(|v| v.as_u64()).unwrap_or(48_000))?;
    let compiled = driver::compile_with(&source, base_dir(&path), false, file_label(&path), use_samples(args));
    if !compiled.ok() {
        return Err(describe(&compiled, None));
    }
    let files = crate::game::export_song(&compiled.song, rate, &dir)?;
    let bytes: u64 = files.iter().filter_map(|f| std::fs::metadata(f).ok()).map(|m| m.len()).sum();
    let names: Vec<String> = files.iter().filter_map(|f| f.file_name()).map(|n| n.to_string_lossy().to_string()).collect();
    Ok(format!(
        "Wrote {} files ({:.1} MB, {} Hz) to {}:\n  {}\n\nA game loads the folder with GameMusic::load_rendered(\"name\", folder) (or load_streamed to read the stems from disk as they play); \
it needs no sample libraries and no salt script. In Unity and Godot (C#): SaltMusic.LoadRendered(\"name\", folder).\n\n{}",
        files.len(),
        bytes as f64 / 1_048_576.0,
        rate,
        dir.display(),
        names.join("\n  "),
        describe(&compiled, None)
    ))
}

/// Write a song's notes and drums as a standard MIDI file, for a DAW.
fn export_midi(args: &Value) -> Result<String, String> {
    let (source, path) = song_input(args, true)?;
    let out = args
        .get("output")
        .and_then(|v| v.as_str())
        .map(|o| absolute(&expand_home(o)))
        .or_else(|| path.as_ref().map(|p| p.with_extension("mid")))
        .ok_or("Pass `output`: the .mid file to write")?;
    if out.extension().and_then(|e| e.to_str()).is_none_or(|e| !e.eq_ignore_ascii_case("mid") && !e.eq_ignore_ascii_case("midi")) {
        return Err(format!("`output` must be a .mid file, not {}", out.display()));
    }
    // Write over a MIDI file salt wrote earlier, and over others only when asked to.
    let ours = |b: &[u8]| b.starts_with(b"MThd") && b.windows(crate::midi::WRITTEN_BY.len()).any(|w| w == crate::midi::WRITTEN_BY);
    web::not_a_link(&out)?;
    if out.exists() && args.get("overwrite").and_then(|v| v.as_bool()) != Some(true) && !std::fs::read(&out).is_ok_and(|b| ours(&b)) {
        return Err(format!(
            "{} exists and salt did not write it: pass overwrite: true to replace it, or choose another `output`",
            out.display()
        ));
    }
    let compiled = driver::compile_with(&source, base_dir(&path), false, file_label(&path), use_samples(args));
    if !compiled.ok() {
        return Err(describe(&compiled, None));
    }
    let title = path.as_ref().and_then(|p| p.file_stem()).map_or("song".to_string(), |s| s.to_string_lossy().to_string());
    let (bytes, notes) = crate::midi::to_midi(&compiled.song, &title);
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {}", dir.display(), e))?;
    }
    // Checked above: a new file, one salt wrote, or overwrite asked for.
    web::write_file(&out, &bytes, true)?;
    let mut text = format!(
        "Wrote {} ({} bytes). Open it in a DAW: each instrument line is a track, the drums are on channel 10.",
        out.display(),
        bytes.len()
    );
    for note in notes {
        text.push_str("\n  ");
        text.push_str(&note);
    }
    Ok(text)
}

/// Read a MIDI file into a salt song; with `path`, write the song there.
fn import_midi(args: &Value) -> Result<String, String> {
    let midi = args
        .get("midi")
        .and_then(|v| v.as_str())
        .map(|p| absolute(&expand_home(p)))
        .ok_or("Pass `midi`: the path of the .mid file to read")?;
    let bytes = crate::sampler::read_file(&midi, MAX_MIDI_BYTES).map_err(|e| format!("Cannot read the MIDI file: {}", e))?;
    let title = midi.file_stem().map_or("song".to_string(), |s| s.to_string_lossy().to_string());
    let imported = crate::midi::to_salt(&bytes, &title)?;
    let wrote = write_new_song(args, &imported.salt)?;
    Ok(format!(
        "{}{}\n\nThe song starts with General MIDI sounds from MuseScore_General (built-in sounds where it is missing); \
swap in better instruments, name the parts and phrases, and check it with check_song.\n\n{}",
        wrote, imported.report, imported.salt
    ))
}

/// Writes a song to the new .slt file `path` names, if it names one: "Wrote `path`. ".
fn write_new_song(args: &Value, source: &str) -> Result<String, String> {
    let Some(p) = args.get("path").and_then(|v| v.as_str()) else {
        return Ok(String::new());
    };
    let p = absolute(&expand_home(p));
    if p.extension().and_then(|e| e.to_str()) != Some("slt") {
        return Err(format!("`path` must be a .slt file, not {}", p.display()));
    }
    web::not_a_link(&p)?;
    if p.exists() {
        return Err(format!("{} exists already; name a new .slt file as `path`", p.display()));
    }
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {}", dir.display(), e))?;
    }
    // A new file only: never over one that appeared meanwhile, never through a link.
    web::write_file(&p, source.as_bytes(), false)?;
    Ok(format!("Wrote {}. ", p.display()))
}

/// salt's composer writes a song in the genres the words name (`crate::compose`).
fn compose_song(args: &Value) -> Result<String, String> {
    let words = args.get("words").and_then(|v| v.as_str()).unwrap_or("").trim();
    if words.is_empty() {
        return Err(format!(
            "Pass `words`: a genre, or a mix by part (\"bossa nova verses with a rock chorus\"). The genres: {}.",
            crate::compose::genre_names().join(", ")
        ));
    }
    let named = crate::compose::words::read(words);
    let mut brief = json!({"style": words});
    for k in ["title", "key", "tempo", "energy", "brightness", "keys", "pad", "lead", "bass"] {
        if let Some(v) = args.get(k) {
            brief[k] = v.clone();
        }
    }
    let brief = crate::compose::Brief::from_json(&brief);
    brief.check()?;
    let seed = args
        .get("seed")
        .and_then(|v| v.as_u64())
        .unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1));
    let (song, local) = crate::compose::on_local_sounds(crate::compose::compose(&brief, seed), seed);
    let wrote = write_new_song(args, &song.source)?;
    let [focus, work, tension] = &song.genres;
    let mut unknown = if named.is_none() { format!("No genre in \"{}\", so it is {}. ", words, song.style) } else { String::new() };
    unknown.extend(song.notes.iter().map(|n| format!("{} ", n)));
    if local.any() {
        let what = local.describe();
        let what = if what.is_empty() { String::new() } else { format!(" ({})", what) };
        let linked = crate::setup::soundfont().is_some();
        let back = match (local.mapped, linked) {
            (true, true) => "setup_samples action \"map\" with path \"none\" goes back to the linked SoundFont; \"soundfont\" with path \"none\" as well goes back to the shippable set",
            (true, false) => "setup_samples action \"map\" with path \"none\" writes songs on the shippable set",
            (false, _) => "setup_samples action \"soundfont\" with path \"none\" writes songs on the shippable set",
        };
        unknown.push_str(&format!(
            "It plays on your own SoundFonts{}: this song stays on this machine, never inside a game ({}). ",
            what, back
        ));
    }
    Ok(format!(
        "{}{}\"{}\": {} ({}), seed {}.\nGenres: focus {}, work {}, tension {}.\n\
Sections: focus (calm), work (a groove), tension (the relative minor), each 8 bars with `layer N` parts that come in as the \
intensity rises, and a two-bar `done` stinger. Play it with play_song, or with game_music to switch sections and set the intensity. \
It is a starting point: give it a theme that returns, change the instruments, write the tunes your way. The same words and seed \
write the same song; another seed, another one.\n\n{}",
        wrote, unknown, song.title, song.style, song.summary, seed, focus, work, tension, song.source
    ))
}

/// Read `source` and/or `path`. With both, the source is written to the path.
fn song_input(args: &Value, allow_write: bool) -> Result<(String, Option<PathBuf>), String> {
    let source = args.get("source").and_then(|v| v.as_str()).map(|s| s.to_string());
    let path = args.get("path").and_then(|v| v.as_str()).map(|p| absolute(&expand_home(p)));
    match (source, path) {
        (Some(src), Some(p)) => {
            if allow_write {
                // Only song files: a path from chat must not be able to replace anything else.
                if p.extension().and_then(|e| e.to_str()) != Some("slt") {
                    return Err(format!("`path` must be a .slt file to write the song to, not {}", p.display()));
                }
                // Nor, through a link named like a song, any other file.
                web::not_a_link(&p)?;
                if let Some(dir) = p.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {}", dir.display(), e))?;
                }
                web::write_file(&p, src.as_bytes(), true)?;
            }
            Ok((src, Some(p)))
        }
        (Some(src), None) => Ok((src, None)),
        (None, Some(p)) => {
            // Only song files, and only ones that read as salt: a path from chat must not
            // turn the error messages (which quote the faulty lines) into a way to read
            // any file, nor hang on a FIFO or device.
            if p.extension().and_then(|e| e.to_str()) != Some("slt") {
                return Err(format!("`path` must be a .slt file, not {}", p.display()));
            }
            let bytes = crate::sampler::read_file(&p, MAX_SONG_BYTES).map_err(|e| format!("Cannot read the song: {}", e))?;
            let src = String::from_utf8(bytes).map_err(|_| format!("{} is not a text file", p.display()))?;
            if !looks_like_salt(&src) {
                return Err(format!(
                    "{} does not read as a salt song (no line of it is salt), so its lines are not shown here. Open it in an editor, or pass the song as `source`.",
                    p.display()
                ));
            }
            Ok((src, Some(p)))
        }
        (None, None) => Err("Pass `source` (song text) or `path` (a .slt file), or both to write the file.".into()),
    }
}

/// The largest song file `path` reads (the longest example is a few KB).
const MAX_SONG_BYTES: u64 = 4 << 20;

/// The largest MIDI file import_midi reads.
const MAX_MIDI_BYTES: u64 = 16 << 20;

/// The words salt statements start with (`section verse`, `bpm 120`, `@salt 1.5`).
const SALT_WORDS: &[&str] = &[
    "@salt",
    "bpm",
    "tempo",
    "key",
    "time_signature",
    "division",
    "beat",
    "swing",
    "section",
    "end_section",
    "end",
    "play",
    "then",
    "loop",
    "instrument",
    "patch",
    "phrase",
    "drumkit",
    "sample",
    "scale",
    "synth",
    "kick",
    "snare",
    "hihat",
    "brief",
    "var",
    "print",
];

/// Whether text read from a file is a salt song (perhaps with mistakes) rather than
/// some other file: no NUL bytes, and it parses, or at least one line that starts
/// like a salt statement parses with no error. Only then are its faulty lines quoted.
fn looks_like_salt(source: &str) -> bool {
    if source.contains('\0') {
        return false;
    }
    let tokens = crate::scanner::scan_tokens(source);
    let mut parser = crate::parser::Parser::new(&tokens.token_list, source);
    parser.set_file(Some("song".into()));
    parser.parse();
    let errors = parser.errors();
    if errors.is_empty() {
        return true;
    }
    let faulty: std::collections::HashSet<usize> = errors
        .iter()
        .filter_map(|e| {
            let at = e.find("--> song:")? + "--> song:".len();
            let digits: String = e[at..].chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse().ok()
        })
        .collect();
    source
        .lines()
        .enumerate()
        .any(|(i, line)| !faulty.contains(&(i + 1)) && line.split_whitespace().next().is_some_and(|word| SALT_WORDS.contains(&word)))
}

fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map(|d| d.join(path)).unwrap_or_else(|_| path.to_path_buf())
    }
}

/// `samples: false` asks for the samples-free version (built-in sounds only).
fn use_samples(args: &Value) -> bool {
    args.get("samples").and_then(|v| v.as_bool()).unwrap_or_else(driver::samples_enabled)
}

/// The name shown in error locations: the song file's name, or "song".
fn file_label(path: &Option<PathBuf>) -> Option<String> {
    Some(path.as_ref().and_then(|p| p.file_name()).map_or("song".to_string(), |n| n.to_string_lossy().to_string()))
}

fn base_dir(path: &Option<PathBuf>) -> Option<PathBuf> {
    path.as_ref().and_then(|p| p.parent()).map(|p| p.to_path_buf())
}

fn describe(compiled: &driver::Compiled, rendered: Option<&music::RenderedSong>) -> String {
    let mut text = String::new();
    if !compiled.errors.is_empty() {
        text.push_str(&format!("{} error(s):\n\n{}", compiled.errors.len(), compiled.errors.join("\n\n")));
        return text;
    }
    text.push_str(&driver::summary(&compiled.song));
    if let Some(r) = rendered {
        if let Some(master) = &r.master {
            text.push_str(&format!("\n{}.", master.describe()));
        } else if r.peak_before_normalize > 0.89 {
            text.push_str(&format!("\nMix peaked at {:.2}; turned down to avoid clipping.", r.peak_before_normalize));
        }
    }
    if !compiled.warnings.is_empty() {
        text.push_str(&format!("\nWarnings:\n- {}", compiled.warnings.join("\n- ")));
    }
    if !compiled.output.is_empty() {
        text.push_str(&format!("\nPrinted:\n{}", compiled.output.join("\n")));
    }
    text
}

fn song_properties() -> Value {
    json!({
        "samples": {"type": "boolean", "description": "false: the samples-free version, where sampled instruments play their `or <builtin>` fallback and drumkit is skipped. Default true."},
        "source": {"type": "string", "description": "The song in salt syntax."},
        "path": {"type": "string", "description": "Absolute path of a .slt file. With `source`, the source is written there first; without, the file is read (a salt song of at most 4 MB). The live player reloads the file whenever it changes."}
    })
}

/// "moved up an octave and 2 semitones".
fn moved_by(shift: i32) -> String {
    if shift == 0 {
        return "kept in the key it was sung".into();
    }
    let (octaves, semis) = (shift.abs() / 12, shift.abs() % 12);
    let mut parts = Vec::new();
    match octaves {
        0 => {}
        1 => parts.push("an octave".to_string()),
        n => parts.push(format!("{} octaves", n)),
    }
    match semis {
        0 => {}
        1 => parts.push("a semitone".to_string()),
        n => parts.push(format!("{} semitones", n)),
    }
    format!("moved {} {}", if shift > 0 { "up" } else { "down" }, parts.join(" and "))
}

/// The tempo a song sets at its top (`bpm 104` or `tempo 104`), outside any section.
fn song_tempo(source: &str) -> Option<f64> {
    source.lines().take_while(|l| !l.trim_start().starts_with("section")).find_map(|l| {
        let mut words = l.split_whitespace();
        match words.next() {
            Some("bpm" | "tempo") => words.next()?.parse().ok(),
            _ => None,
        }
    })
}

/// Open `url` in the person's browser (not with `SALT_NO_BROWSER` set). Whether it did.
fn open_in_browser(url: &str) -> bool {
    if std::env::var_os("SALT_NO_BROWSER").is_some() {
        return false;
    }
    let command = if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(url).status()
    } else if cfg!(windows) {
        std::process::Command::new("cmd").args(["/C", "start", "", url]).status()
    } else {
        std::process::Command::new("xdg-open").arg(url).status()
    };
    command.is_ok_and(|s| s.success())
}

/// Listen to a recording: what salt heard, and a salt sketch of it (written to `output`
/// when given, a .slt file).
fn listen_audio(args: &Value) -> Result<String, String> {
    let path = args.get("path").and_then(|v| v.as_str()).ok_or("Pass the recording as `path`")?;
    let path = absolute(&expand_home(path));
    let number = |name: &str| args.get(name).and_then(|v| v.as_f64());
    let (from, to) = (number("from"), number("to"));
    let title = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "recording".to_string());
    let (report, sketch) = match args.get("mode").and_then(|v| v.as_str()).unwrap_or("song") {
        "song" => {
            let heard = crate::listen::listen_file(&path, from, to)?;
            (heard.report(), heard.to_salt(&title))
        }
        "melody" => {
            let instrument = args.get("instrument").and_then(|v| v.as_str()).unwrap_or("ship_piano");
            let heard = crate::listen::melody_file(&path, number("bpm"), from, to)?;
            (heard.report(), heard.to_salt(&title, instrument))
        }
        other => return Err(format!("Unknown mode '{}': use song or melody", other)),
    };
    match args.get("output").and_then(|v| v.as_str()) {
        Some(out) => {
            let out = absolute(&expand_home(out));
            if out.extension().and_then(|e| e.to_str()) != Some("slt") {
                return Err(format!("`output` must be a .slt file, not {}", out.display()));
            }
            let overwrite = args.get("overwrite").and_then(|v| v.as_bool()) == Some(true);
            web::not_a_link(&out)?;
            if out.exists() && !overwrite {
                return Err(format!("{} exists: pass overwrite: true to replace it, or choose another name", out.display()));
            }
            web::write_file(&out, sketch.as_bytes(), overwrite)?;
            Ok(format!("{}\nWrote the sketch to {} (play_song with that path plays it).", report, out.display()))
        }
        None => Ok(format!("{}\nSKETCH (pass `output` to save it as a .slt file)\n{}", report, sketch)),
    }
}

fn tool_list() -> Value {
    let mut play_props = song_properties();
    play_props["from_section"] = json!({"type": "string", "description": "Jump to the first time this section plays."});
    play_props["immediately"] =
        json!({"type": "boolean", "description": "Swap the new version in now instead of at the next bar line. Default false."});
    let mut render_props = song_properties();
    render_props["output"] =
        json!({"type": "string", "description": "Absolute path of the .wav to write. Defaults to the song's path with .wav."});
    render_props["loop"] = json!({"type": "boolean", "description": "true: exact-length seamless loop for background music (tails wrap to the start). false (default): plays once and rings out."});
    render_props["sample_rate"] = json!({"type": "integer", "description": "Default 44100."});
    render_props["overwrite"] = json!({"type": "boolean", "description": "Replace a WAV file that exists (one render_song wrote in this session is replaced anyway). Default false."});
    render_props["sections"] = json!({"type": "array", "items": {"type": "string"}, "description": "Render only these sections, in this order (default: the song's `play` order). Each plays as many times as it loops."});
    render_props["layer"] = json!({"type": "integer", "description": "Render only the parts in this intensity layer (0-9): one stem, as export_song writes it. Default: every part."});
    let mut game_props = song_properties();
    game_props["action"] = json!({"type": "string", "enum": ["load", "intensity", "param", "event", "go_to", "then", "stinger", "volume", "stop", "play", "status"], "description": "load: play the song (`source`/`path`) as game music. intensity: set it to `value`. param: move the song's parameter `param` (declared with `param name`) to `value` 0-1. event: report `event` (declared with `event name`) so the song's rules (`on hit: stinger thud`) run; the reply says what they did. go_to: switch to `section` at `when` and repeat it. then: play `section` after the current one ends. stinger: play `section` once on top. volume: `value` 0-2. stop: fade out over `fade`. play: start the loaded song again. status (default)."});
    game_props["value"] = json!({"type": "number", "description": "For intensity (and load): 0 to 9, fractions blend a layer in part way; parts in `layer N` play from N up. For param: 0 to 1. For volume: 0 to 2."});
    game_props["section"] = json!({"type": "string", "description": "For go_to, then and stinger."});
    game_props["event"] = json!({"type": "string", "description": "For event: the event's name, as the song declares it (`event hit`)."});
    game_props["param"] =
        json!({"type": "string", "description": "For param: the name of a parameter the song declares (`param danger`)."});
    game_props["when"] = json!({"type": "string", "enum": ["now", "beat", "bar", "end"], "description": "For go_to (default bar) and stinger (default beat): now, the next beat, the next bar line, or the end of the playing section."});
    game_props["fade"] = json!({"type": "number", "description": "Seconds. intensity: how long the layers take to fade (default 2). param: how long it glides (default 0.5). go_to: the crossfade. stop: the fade out (default 1.5)."});
    let mut export_props = song_properties();
    export_props["output"] = json!({"type": "string", "description": "Absolute path of the folder to write into. Defaults to a folder next to the song named after it."});
    export_props["sample_rate"] = json!({"type": "integer", "description": "Default 48000."});
    let mut midi_props = song_properties();
    midi_props["output"] =
        json!({"type": "string", "description": "Absolute path of the .mid file to write. Defaults to the song's path with .mid."});
    midi_props["overwrite"] =
        json!({"type": "boolean", "description": "Replace a .mid file that salt did not write (one salt wrote is replaced anyway)."});
    let import_props = json!({
        "midi": {"type": "string", "description": "Absolute path of the .mid file to read."},
        "path": {"type": "string", "description": "Optional absolute path of a new .slt file to write the song to (never an existing one)."}
    });
    json!([
        {
            "name": "salt_reference",
            "title": "Salt language reference",
            "description": "The salt music language: syntax, instruments, drum kit, scales and examples. Read this before writing a song.",
            "inputSchema": {"type": "object", "properties": {}},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "song_examples",
            "title": "Example songs by genre",
            "description": "Complete example songs to use as templates: game themes (adventure main theme, village loop with intensity layers, SNES-style battle theme with a stinger; all from shippable sounds), lofi, rock, orchestral (fantasy), chiptune, trap (808), funk, jazz. Without `genre`, lists them.",
            "inputSchema": {"type": "object", "properties": {"genre": {"type": "string", "description": "adventure, village, battle, lofi, rock, orchestral, chiptune, trap, funk or jazz"}}},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "plan_song",
            "title": "Plan a song from the user's words",
            "description": "Call this first when the user describes a song in words (\"something calm for a rainy village, like an old RPG\"). Returns how to turn their words into a brief: a block at the top of the .slt file that keeps their words, says what they asked for (tempo, key, form, climax, lead, parts, length, game or track) and marks what you chose. check_song and analyze_song then check the song against it. Also says what salt read from the words (tempo, length, instruments, a matching song_examples genre, and the genres compose_song knows, part by part).",
            "inputSchema": {"type": "object", "properties": {"words": {"type": "string", "description": "The user's description of the song, exactly as they said it."}}, "required": ["words"]},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "compose_song",
            "title": "Compose a song in a genre",
            "description": "salt's composer writes a whole song in a genre, or a mix of genres by part (\"bossa nova verses with a rock chorus\", \"cool jazz with a heavy metal bridge\"): its own grooves, harmony, bass lines, shippable instruments and effect chains. About a hundred genres in twelve families (rock, metal, pop, hip-hop and R&B, electronic, jazz and blues, soul and funk, country and folk, classical, Latin, Caribbean and African, and flamenco, fado, filmi, qawwali). The song has focus, work and tension sections with `layer N` parts and a `done` stinger, so it plays as game music too. A starting point to edit, or quick music when the user wants something now; for a song written to their brief, plan_song first.",
            "inputSchema": {"type": "object", "properties": {
                "words": {"type": "string", "description": "The genres, in words: \"thrash metal\", \"lo-fi hip-hop\", \"salsa verses, a k-pop chorus and a death metal breakdown\"."},
                "key": {"type": "string", "description": "Optional key, e.g. \"D minor\"."},
                "tempo": {"type": "number", "description": "Optional bpm; by default one that suits the genre."},
                "energy": {"type": "number", "description": "0 calm .. 1 busy; kept within what the genre allows."},
                "brightness": {"type": "number", "description": "0 dark .. 1 bright."},
                "title": {"type": "string"},
                "seed": {"type": "integer", "description": "The same words and seed write the same song."},
                "path": {"type": "string", "description": "Optional absolute path of a new .slt file to write the song to (never an existing one)."}
            }, "required": ["words"]},
            "annotations": {"readOnlyHint": false}
        },
        {
            "name": "find_instruments",
            "title": "Find sampled instruments",
            "description": "List sampled instruments on this machine that `instrument` / `drumkit` can load: Logic Pro .exs instruments, .sfz files, SoundFont presets (`file.sf2#Preset`, one per preset), Decent Sampler presets (.dspreset) and Ableton Live Sampler/Simpler presets (.adv, .adg) in the usual folders (and any `folders` given). Filter with `query`, e.g. piano, strings, kit.",
            "inputSchema": {"type": "object", "properties": {
                "query": {"type": "string", "description": "Only paths containing this text (case-insensitive)."},
                "folders": {"type": "array", "items": {"type": "string"}, "description": "Extra folders to search."}
            }},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "check_song",
            "title": "Check a song",
            "description": "Compile a song without playing it: returns errors (with line numbers and suggestions) or the arrangement and length, and, when the song has a brief, which of its lines the song meets.",
            "inputSchema": {"type": "object", "properties": song_properties()},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "analyze_song",
            "title": "Analyze a song (your ears)",
            "description": "Renders the song and describes how it sounds, since you cannot listen: loudness of each section (does it build to a late climax?), the key and the chords that actually sound in every bar (compare with what you meant), semitone clashes between parts, melody notes that sound sour over their chord, the melody's range, steps and leaps, rests and recurring figures, each part's register, low end and brightness, out-of-tune sampled instruments (measured), built-in sounds listening tests found grating, and the balance of the mix (parts that bury the melody or cannot be heard; mix_levels has the numbers). Call it after every significant change, and fix what it flags before calling the song done.",
            "inputSchema": {"type": "object", "properties": song_properties()},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "show_notes",
            "title": "Show a section's notes",
            "description": "One section bar by bar: every part's notes by name with beat and length (C#5@2x1.5 = C#5 on beat 2 for 1.5 beats; A3+D4 = a chord) and the chord sounding in each bar. Use it to check that scale degrees turned into the notes you meant, and to look closely at bars analyze_song flags.",
            "inputSchema": {"type": "object", "properties": {
                "source": {"type": "string", "description": "The song in salt syntax."},
                "path": {"type": "string", "description": "Or a .slt file."},
                "section": {"type": "string", "description": "The section to show."},
                "from_bar": {"type": "integer", "description": "First bar (default 1)."},
                "to_bar": {"type": "integer", "description": "Last bar (default the section's end)."},
                "samples": {"type": "boolean"}
            }, "required": ["section"]},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "mix_levels",
            "title": "Measure the mix",
            "description": "How loud each part is in each section: every part rendered on its own (no reverb, no normalising) and measured, in dB against the loudest part anywhere, with what that means for the mix: parts louder than the melody (pads and Rhodes chords should sit a few dB under the tune, counter-lines under it, the bass no more than about 5 dB over it and the drums no more than 3), parts too quiet to be heard (ghost notes 25 dB down), sections that bury the tune. analyze_song gives the same verdicts without the table; use this while you set `volume` on lines, then re-measure.",
            "inputSchema": {"type": "object", "properties": song_properties()},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "check_tuning",
            "title": "Measure an instrument's tuning",
            "description": "Measure how far a sampled instrument (.sfz, .exs, a SoundFont preset `file.sf2#Preset`, a folder) is from A440 at a few notes and give the `tune` value that fixes it. Libraries can be 10-20 cents off, which sounds sour against other instruments.",
            "inputSchema": {"type": "object", "properties": {"path": {"type": "string", "description": "The instrument file (~ allowed)."}}, "required": ["path"]},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "setup_samples",
            "title": "Set up sample libraries",
            "description": "Which instrument samples salt uses. Call it first. action \"status\" (default): what is on this machine (Logic Pro's or GarageBand's library, Ableton Live's Sampler and Simpler instruments, Decent Sampler instruments, Reason, the free libraries: the shippable set (FreePats + MuseScore_General, 140 MB, made to go inside a game; VSCO and Salamander may ship too), VSCO 2, Salamander piano and Sonatina, the user's own SFZ files and SoundFonts), what is in use and which may ship in a game. action \"choose\" with `sources` (e.g. [\"shippable\", \"logic\"], or [\"builtin\"] for synthesized sounds only) saves the choice; instrument_catalog and find_instruments then offer only those. action \"download\" with `sources` fetches free libraries in the background (ask the user first, with the size). action \"soundfont\" with `path` (a General MIDI .sf2/.sf3 of the user's, or \"none\") links it for composed music. action \"map\" (seconds) scans all the user's SoundFonts instead, by General MIDI program or by the instrument their names say, measures each and saves a sound map: each composed song then takes one palette (a folder of fonts, or a General MIDI bank). compose_song and the mood player use either; such songs stay on this machine, never inside a game. Never choose, download, map or link without the user's answer.",
            "inputSchema": {"type": "object", "properties": {
                "action": {"type": "string", "enum": ["status", "choose", "download", "map", "soundfont"]},
                "path": {"type": "string", "description": "For soundfont: the .sf2 or .sf3 file, or \"none\" to unlink it. For map: a folder to scan instead of the usual ones, or \"none\" to remove the map."},
                "sources": {"type": "array", "items": {"type": "string"}, "description": "Source ids: shippable, logic, garageband, ableton, decentsampler, vsco, salamander, sonatina, own, builtin."}
            }}
        },
        {
            "name": "instrument_catalog",
            "title": "Recommended instruments",
            "description": "The sampled instruments that sound good (installed on this machine), grouped by role, with measured tuning and a ready-to-copy declaration line each. Start here when choosing instruments; use find_instruments to search everything else.",
            "inputSchema": {"type": "object", "properties": {}},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "play_song",
            "title": "Play / update the song",
            "description": "Play a song on the user's speakers in the live player, looping. If a song is already playing, the new version swaps in at the next bar without stopping, so call this after every edit. On errors nothing changes and the previous version keeps playing. Returns the URL of the player page (play/stop button, timeline, editor).",
            "inputSchema": {"type": "object", "properties": play_props}
        },
        {
            "name": "control_player",
            "title": "Control the player",
            "description": "Stop, resume, restart, jump to a section, or set the volume of the live player.",
            "inputSchema": {"type": "object", "properties": {
                "action": {"type": "string", "enum": ["stop", "resume", "restart", "seek", "volume"]},
                "section": {"type": "string", "description": "For seek: the section to jump to."},
                "volume": {"type": "number", "description": "For volume: 0 to 2, 1 is normal."}
            }, "required": ["action"]}
        },
        {
            "name": "player_status",
            "title": "Player status",
            "description": "What the live player is doing: playing or stopped, position, current section, version, and errors from the latest edit.",
            "inputSchema": {"type": "object", "properties": {}},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "render_song",
            "title": "Render to WAV",
            "description": "Write a song to a WAV file. With no `source` or `path`, renders exactly the song the live player is playing. Use loop: true for seamless game background music. `sections` and `layer` render part of the song: one section, or one intensity layer's stem. An existing WAV is replaced only with overwrite: true, or if render_song wrote it in this session.",
            "inputSchema": {"type": "object", "properties": render_props}
        },
        {
            "name": "game_music",
            "title": "Play it as game music",
            "description": "Play a song the way a game plays it (salt::game::GameMusic): sections the game switches between, `layer N` parts that come in as the intensity rises, stingers on top. action \"load\" starts the song (at intensity `value`, default 0, so only layer 0 plays); then raise the intensity, go_to another section at the next bar or the section's end, queue one with then, or fire a stinger, and listen to each transition. It plays through the speakers; the live player stops while it plays, and play_song stops it.",
            "inputSchema": {"type": "object", "properties": game_props}
        },
        {
            "name": "listen_audio",
            "title": "Listen to a recording",
            "description": "Hear an audio file (WAV, AIFF, FLAC, Ogg; MP3 and AAC on macOS) and write what was heard as a salt sketch to start from. mode \"song\" (default), for a mixed song: the tempo and bar lines, the key, the chord in each half bar, the kick, snare and hi-hat patterns, each bar's loudness, the parts (verse, chorus, breaks, fades) with the ones that sound alike named alike, and the lead line (the strongest steady line in the middle of the stereo field: usually the vocal or lead synth) and the bass line, note by note; the sketch has a section per kind of part with its chords (Rhodes), the bass, the lead and the drums, in the order heard. The lead from a full mix is a first draft: where another part is louder, it follows that part, so check it against the recording (or have the person hum it with record_melody). mode \"melody\", for one voice (a hum, a sung line, a solo instrument, a vocal stem): the notes, named after allowing for a voice that is out of tune, on a 16th grid at `bpm` (or a guessed tempo); the sketch is that melody on `instrument`. Then edit the sketch and play_song it.",
            "inputSchema": {"type": "object", "properties": {
                "path": {"type": "string", "description": "The recording (~ allowed)."},
                "mode": {"type": "string", "enum": ["song", "melody"], "description": "song (default): a mixed song. melody: one voice, note by note."},
                "bpm": {"type": "number", "description": "melody: the tempo, if known (else guessed from the notes)."},
                "instrument": {"type": "string", "description": "melody: what plays it in the sketch, a built-in sound or a catalog name (default ship_piano)."},
                "from": {"type": "number", "description": "Listen from this second."},
                "to": {"type": "number", "description": "Listen up to this second."},
                "output": {"type": "string", "description": "Write the sketch to this .slt file (else it is returned)."},
                "overwrite": {"type": "boolean", "description": "Replace `output` if it exists. Default false."}
            }, "required": ["path"]},
            "annotations": {"readOnlyHint": false}
        },
        {
            "name": "record_melody",
            "title": "Record a hummed melody",
            "description": "Let the person hum, sing or whistle a melody into their microphone, and write it down as notes. The live player's page (opened in their browser if it is not open) shows `prompt` and a Record button; this waits for the take (`wait` seconds), then returns the notes as hum mode hears them (named after allowing for a voice that is out of tune, on a 16th grid) and a salt sketch on `instrument`. With play_along, the song in the player plays while they record (from `from_section` or `from` seconds), so they can hum along: the notes then land on the song's own bars and tempo, moved to the key, octave and beat the song plays them in when that is clear (people hum where it suits their voice, a little ahead or behind), and the result says how far. Tell the person what to hum before calling, and to wear headphones when the song plays along. The take is saved as a WAV (`save_audio`, else a temporary file) for listen_audio.",
            "inputSchema": {"type": "object", "properties": {
                "prompt": {"type": "string", "description": "Shown on the page, e.g. \"Hum the chorus hook\"."},
                "play_along": {"type": "boolean", "description": "Play the song in the player while recording. Default false."},
                "from_section": {"type": "string", "description": "play_along: start the song at this section."},
                "from": {"type": "number", "description": "play_along: start the song at this second."},
                "bpm": {"type": "number", "description": "The tempo of the notes. Default: the song's with play_along, else guessed from the notes."},
                "instrument": {"type": "string", "description": "What plays the melody in the sketch: a built-in sound or a catalog name (default ship_piano)."},
                "title": {"type": "string", "description": "The sketch's title."},
                "output": {"type": "string", "description": "Write the sketch to this .slt file (else it is returned)."},
                "save_audio": {"type": "string", "description": "Keep the take as this .wav file."},
                "overwrite": {"type": "boolean", "description": "Replace `output` or `save_audio` if they exist. Default false."},
                "wait": {"type": "number", "description": "Seconds to wait for the take (5-600, default 150)."},
                "use_last": {"type": "boolean", "description": "Do not ask again: write down the last take recorded on the page."}
            }},
            "annotations": {"readOnlyHint": false}
        },
        {
            "name": "export_song",
            "title": "Export for a game",
            "description": "Write a song as a game ships it: one WAV per section and intensity layer (16-bit mono) and song.json with the order, tempo, bars and levels, into a folder. GameMusic::load_rendered (Rust) or SaltMusic.LoadRendered (Unity, Godot) plays it with no sample libraries. Writes over an earlier export in the same folder (one with salt's song.json), never over other WAV files.",
            "inputSchema": {"type": "object", "properties": export_props}
        },
        {
            "name": "export_midi",
            "title": "Export a MIDI file",
            "description": "Write a song as a standard MIDI file for a DAW or notation program: a tempo track with the meter, key and section markers, one track per instrument line (General MIDI program guessed from the sound, volume and pan as controllers) and the drums on channel 10. Swing and dynamics are kept; effects and samples are not.",
            "inputSchema": {"type": "object", "properties": midi_props}
        },
        {
            "name": "import_midi",
            "title": "Import a MIDI file",
            "description": "Read a MIDI file (format 0 or 1) into a salt song to edit: notes on a sixteenth grid with ties and chords, dynamics from velocities, channel 10 as drum patterns, sections of 8 bars written once when they repeat, the key from the file or guessed from the notes. Returns the song text and a report of what became what; with `path` it also writes the .slt file.",
            "inputSchema": {"type": "object", "properties": import_props, "required": ["midi"]}
        }
    ])
}

/// Example songs, one per genre, compiled into the binary.
pub const EXAMPLES: [(&str, &str, &str); 10] = [
    (
        "lofi",
        "Lo-fi hip hop (swing, kick-locked bass with slides, accents and ghost notes, sampled piano, room to breathe)",
        include_str!("../examples/songs/lofi_rainy_window.slt"),
    ),
    (
        "rock",
        "Fast rock (riff, pre-chorus build, hook with rests, solo, final chorus up a step, bass sliding into choruses)",
        include_str!("../examples/songs/rock_gravel_road.slt"),
    ),
    (
        "orchestral",
        "Orchestral waltz for a fantasy game (VSCO orchestra, theme passed between instruments, slow build, glissando)",
        include_str!("../examples/songs/orchestral_great_hall.slt"),
    ),
    (
        "chiptune",
        "NES-style stage theme (ABABCA form, pitch bends, harmony line, key change up a step)",
        include_str!("../examples/songs/chiptune_megabolt_stage.slt"),
    ),
    (
        "trap",
        "Half-time trap with a sliding 808 locked to the kick, triplet hi-hat rolls, sparse strings and bell",
        include_str!("../examples/songs/trap_courtyard_duel.slt"),
    ),
    (
        "funk",
        "Sixteenth-note funk vamp (syncopated bass, chopped guitar, horn stabs, sax solo)",
        include_str!("../examples/songs/funk_slick_shoes.slt"),
    ),
    (
        "jazz",
        "Medium swing (swing 0.66, ii-V-I, walking upright bass, epiano comping, sax, ride)",
        include_str!("../examples/songs/jazz_late_train.slt"),
    ),
    ("adventure", "Game main theme: a D major hook with a dotted push and a leap loops on upright piano while the band builds, then the trumpet takes it over a fingerstyle bass locked to the kick; a breakdown, a final chorus up a step and a music-box ending (shippable sounds only)", include_str!("../examples/songs/theme_adventure.slt")),
    ("village", "Village / hub loop for a game: a calm 3/4 theme in two looping sections; layer 0 is complete (nylon guitar or harp, clarinet or flute tune), layer 1 adds pizzicato, kalimba answers, a counter-line and a shaker (shippable sounds only)", include_str!("../examples/songs/theme_village.slt")),
    ("battle", "Battle theme through `snes 1` (the Super Nintendo sound chip): a string ostinato drives a trumpet tune with timpani and a power kit; a fight section that loops and a short victory stinger (shippable sounds only)", include_str!("../examples/songs/theme_battle_snes.slt")),
];

fn examples(args: &Value) -> Result<String, String> {
    match args.get("genre").and_then(|v| v.as_str()) {
        None | Some("") => {
            let mut text = String::from("Example songs (call again with `genre` to get one):\n");
            for (genre, description, _) in EXAMPLES {
                text.push_str(&format!("- {}: {}\n", genre, description));
            }
            Ok(text)
        }
        Some(genre) => EXAMPLES
            .iter()
            .find(|(g, _, _)| g.eq_ignore_ascii_case(genre))
            .map(|(_, description, source)| format!("{}\n\n```salt\n{}```", description, source))
            .ok_or_else(|| {
                format!("No example for '{}'. Available: {}", genre, EXAMPLES.iter().map(|(g, _, _)| *g).collect::<Vec<_>>().join(", "))
            }),
    }
}

pub fn reference() -> String {
    format!(
        r#"# Salt music language

A song starts with `@salt 1` (the language version it is written in), then global settings, then
sections, then a `play` line. `//` starts a comment. One statement per line. Call song_examples for
complete songs in many genres.

```salt
@salt 1                   // the language version: always the first line
tempo 92                  // quarter notes per minute (10-1000); `bpm 92` is the same
time_signature 6/8        // N/M, M = 1 2 4 8 16 32; a bar holds N*4/M quarter notes (6/8 = 3, 7/8 = 3.5)
key D dorian              // the key (`scale D_dorian` is the same): spelling, scale degrees, the analysis
swing 0.6                 // 0.5 straight .. 0.66 triplet swing; per section or whole song
reverb 0.35               // the song's hall, 0..1: what every line sends it unless the line sets its own

instrument flute = flute_solo volume 0.8   // a name from instrument_catalog, with settings every line of it starts with
instrument bass  = finger_bass

phrase hook = q.A4 eD5 _ F5 |              // a melody to reuse: hook, hook+2 (moved 2 steps up the key)

section intro
  celesta q.A5 eB5 C6 D6 | h.F5 |          // note names; a note without a length takes the last one
  strings octave 3 h.{{Dm7}} | h.{{G7}} |      // chord symbols in braces; [F3 A3 C4] for exact notes
  loop 2                                   // this section repeats twice
end

section groove
  kick   "x.....x..x..|x.....x.....|"  // drum pattern: one character per step
  snare  "...X.....X..|...X.....Xo.|"  // x hit, X accent, o ghost, . rest, | bar line
  hihat  @ 1:12                        // or beat numbers (default: beats of the time signature)
  bass   q.D2 q.A1 | q.G1 q.D2 |
  flute  mf: hook hook+2               // dynamics are labels
  then   q.A4 eG4 F4 E4 | h.D4 |       // `then` continues the previous instrument line
end

play intro, groove*2, intro             // name*N repeats; without `play`, sections play in order
```

## Notes (melody lines)
- A note is a length letter, an optional `.` (dotted, x1.5), then a note name or `_` for a rest.
- Lengths: `w` whole = 4 beats, `h` half = 2, `q` quarter = 1, `e` eighth = 0.5, `s` sixteenth = 0.25.
  Write a length only when it changes: in `q.A4 eD5 _ F5 qE5` the `_` and `F5` are eighths too.
  A line (and a phrase) must give its first note a length.
- Note names: a letter, an optional `#` or `b`, an octave: `C4` is middle C, `A4` is 440 Hz, `F#3`, `Bb2`.
  Note names do not depend on `octave` or the key, so what you read is what plays.
  To move a song (or a section or line) to another key, use `transpose N` in semitones
  (D minor to F minor: `transpose 3`); changing `key` alone does not move note names.
- Chords: `q{{Dm7}}` plays a chord symbol for a quarter note, the root in the line's `octave` and the
  other tones above it (`{{C/E}}` puts E below). Kinds: m, 5, 7, maj7, m7, mmaj7, m7b5, dim, dim7, aug,
  sus2, sus4, 7sus4, 6, m6, 6/9, m6/9, add9, madd9, 9, m9, maj9, 11, m11, 13, m13, maj13, 7b9, 7#9,
  7#11, maj7#11, 7b13 (and the usual other spellings: min, -, M7, o, ø, +, sus). For an exact voicing write the notes:
  `h[F3 A3 C4 E4]`, or stack them on a note: `qD5 & F5 & A5`.
- Scale degrees still work and are best for phrases you move around: `q5` is the 5th degree of the key
  in the line's `octave` (1 the root, 8 the root an octave up, 0 the step below; `q7b` flat, `e4s`
  sharp; in chords `q1 & 3b & 5`). `hook+2` moves a phrase 2 steps up the key, whether it is written
  in degrees or note names; `hook-1` one step down.
- `|` marks a bar line. Optional, but each bar a `|` closes (the first on a line too) is checked against
  the time signature, so use them: they catch rhythm mistakes.
- `~` between two notes slides from the first into the second: `qA4 ~ hA5` glides up an octave,
  `eC2 ~ eF2` slides a bass into the next chorus. Use slides on 808s, basses, leads and string sweeps,
  sparingly: one per phrase reads as an expressive bend, every note reads as out of tune.
- Each instrument line starts at the top of its section, so several lines play together (a band).
  `then` on the next line continues the same instrument where it stopped (same settings). So does a
  line of notes indented further than the instrument's name, for wrapping a long line:
  `acid octave 2 eA2 A2 A3 A2 | eA2 A2 E3 A2 |` then, below it and indented past `acid`,
  `eA2 A2 A3 A2 | eF2 F2 G2 G2 |`.
  Bare note lines at the instrument names' own indent use the section's `wave` and continue from
  where the previous bare line ended.
- A section lasts as many whole bars as its longest line or drum pattern. Shorter drum patterns repeat
  to fill it; melodic lines do not repeat, so write them out (with `then`) to the full length.
- `end` closes a section (`end_section` is the same).

## How to write a good song with these tools (you cannot hear it)
1. Samples: setup_samples (once, with the user), then choose instruments with instrument_catalog (it marks
   the built-in sounds listening tests found grating, and lists the user's own measured instruments from
   ~/.config/salt/catalog.json: add an entry there for every instrument you measure and like, and
   `"avoid"` on any the user dislikes, so analyze_song warns about it).
2. Plan before writing. When the user describes the song in words, plan_song turns them into a brief
   (below); show it to them first. Then plan the form (intro, A, B, A', bridge or breakdown, climax,
   ending), the chord progression of each section, and one short melodic motif the whole song develops.
3. Write it, then check_song until there are no errors, no Arrangement notes and no `!` in BRIEF.
4. analyze_song: compare its chord line with the progression you meant; fix every semitone clash and
   sour melody note it lists unless you meant it; make sure the loudest section comes late; give the
   melody rests; let the main figure return in several sections; fix any tuning it reports.
5. Balance: analyze_song ends with BALANCE verdicts, measured on each part alone. Fix every one: set
   `volume N` on the line (e.g. `rhodes octave 3 volume 0.35 ...`) until the tune leads in every
   section. mix_levels shows the numbers (dB per part per section) while you adjust. Targets: the tune
   on top; bass and drums 1-5 dB under it (or level with it); chords, Rhodes and pads 5-10 dB under;
   ghost notes and colour 12-20 dB under; nothing 25 dB down (it will not be heard). The climax no more
   than about 6 dB over the song's typical level, and a quieter ending after it.
6. show_notes on any bar that looks wrong: it spells out every note, so degree mistakes show up.
7. Repeat 4-6 until the analysis is clean, then render_song or play_song.

## Briefs: what the song is meant to be
A brief at the top of the file keeps the user's words and what they asked for. The music ignores it;
check_song and analyze_song check the song against it (BRIEF: `ok` met, `!` missed, `?` judge it
yourself). End a line with `// chosen` when you decided it rather than the user. All lines optional:
```
brief "a calm loop for a rainy village, a bit like an old RPG"
  mood calm, wistful
  for game                 // or: for track (game: every sound must ship)
  tempo 72-84              // or one number
  key dorian               // a mode, or a root and mode: D dorian
  time 3/4
  length 1:30-2:30         // or one target, met within a tenth
  form intro a b a         // the sections in the order they play
  climax b                 // the loudest section (measured)
  quiet intro              // quieter than most of the song (measured)
  lead flute               // carries the tune in at least half the sections that have one (measured)
  parts flute harp bass    // must play; avoid lists ones that must not
  layers 2                 // the highest intensity layer
  character "a bar of rain-like plucks before each return of the tune"   // chosen
end_brief
```

## Expression: dynamics, swells, envelopes, feel
- Dynamic marks go in note lines and last until the next one (each line starts at mf):
  `ppp pp p mp mf f ff fff`. `violins p q1 q3 f q5 q8`.
- Hairpins: `<` gets louder and `>` softer, over the notes up to the next mark: `p < q1 q3 q5 q8 f`.
  On one long note it swells inside the note: `strings pp < w1 & 3 & 5 ff`.
  A hairpin must end at a mark on the same line (or in the same phrase).
- Sampled instruments play their recorded soft, medium or loud layer to match (a soft violin sounds
  softer, not just quieter), and notes ring on with the library's own release.
- `attack N` and `release N` (seconds, 0-4) after the instrument change how notes start and end:
  `strings attack 0.4 ...` swells in, `violins release 0.08 ...` gives short, clipped notes,
  `harp release 0.05 ...` damps the strings. Like `octave` and `volume`, they go before the notes.
- Songs render in stereo with instruments seated as usual (violins left, cellos/basses right, harp left,
  brass behind); `pan N` (-1 left to 1 right) after an instrument overrides it, e.g. two guitars at -0.5 and 0.5.
- Connected notes in a sustained line (strings, winds, brass, choir) play legato automatically: write
  melodies as joined notes (no tiny gaps) where they should sing, and leave rests where they should breathe.
- `reverb` is a concert hall: 0.25-0.35 for bands and lo-fi, 0.4-0.5 for orchestra, 0.6+ for a cathedral.
  `room "Prince Hall"` (song-wide) uses a recorded space from Logic's library instead: a real hall,
  church, chamber or plate; `reverb` then sets how much of it is heard. instrument_catalog lists them.
- Effects on a line go after the instrument (or a drum, before its pattern), like `volume`, and run in
  the order written: `drive N` (amp), `crush N` (bit crusher), `snes N`, `lowpass N` / `highpass N`
  (Hz, 20-20000), `eq N dB` (a band around N Hz, -24 to 24 dB; `eq low N dB` and `eq high N dB` are
  shelves; a line can carry several), `compress N` (0-1: evens the line out, its quiet notes come up).
  `guitar crush 0.3 drive 0.6 ...` crushes, then distorts. Then two sends:
  `reverb N` (how much of the line goes to the song's hall; `reverb 0` keeps it dry) and `delay N`
  (an echo one beat later, ping-ponging left and right). `piano reverb 0.5 volume 1.6 mf ...` puts the
  tune in the hall while `bass reverb 0 lowpass 900 ...` stays dry and dark; `snare reverb 0.7 "..."`.
  With no song-wide `reverb`, only lines that ask for it are in the hall.
- Ramps move a line's setting over a section (automation): `ramp pad lowpass 300 to 9000` (the whole
  section), `ramp hihat volume 0 to 1 bars 1-4`, `ramp pad pan -0.8 to 0.8 bar 8`, written among the
  section's lines. They move `volume`, `pan`, `reverb`, `delay`, `lowpass`, `highpass`, `drive` and
  `crush`; before a ramp the setting holds its first value, after it its last; ramps on one setting
  take turns over different bars. Use them for builds (a filter opening into a drop, a part fading in),
  for a pad drifting across the stereo field, and for an amp or a crusher coming in.
- Parameters are numbers 0-1 the game sets while the music plays (game music): `param danger`
  (starts at 0) or `param underwater 0.2`, declared outside the sections, then ramps that follow them,
  also outside the sections: `ramp layer 2 volume 0 to 1 with danger`, `ramp mix lowpass 20000 to 600
  with underwater`, `ramp mix volume 1 to 0.6 with underwater` (the mix moves volume, lowpass or
  highpass; a layer moves its volume). The game calls set_param; game_music's action "param" tries it.
- Mix with EQ before volume: `pad eq 300 -4` clears mud under the tune, `eq 2500 3` brings a melody
  forward without making it louder, `bass eq low 80 3` adds weight, `eq high 8000 -3` softens a harsh
  sample. `compress 0.4-0.6` holds a bass or a lead steady; on a drum line it fattens each hit.
- Master the whole mix with one `master` line outside the sections, after mixing the lines:
  `master eq low 30 -6 eq high 8000 2 compress 0.3 loudness -16`. It takes `eq`, `lowpass`,
  `highpass`, `compress N` (0-1, a glue compressor over both channels), then the level: `limit N`
  (N dB louder into a limiter holding the peaks at -1 dBFS) or `loudness N` (LUFS, -40 to -5:
  -14 for streaming, -18 to -23 for game music under effects and voices). The render reports the
  loudness reached and how much the limiter took off; keep that to a few dB. Without a master line
  a render is only normalised to a -1 dBFS peak.
- `drive N` (0-1) after an instrument runs the line through a guitar amp: use it on a sampled clean
  guitar (Logic's Vintage Strat) for rock: `strat octave 3 drive 0.65 e1 & 5 e1 & 5 ...` (power chords),
  `drive 0.4` for a lead. Prefer it to the built-in `overdrive`, which sounds harsher.
- `snes N` (0-1): the Super Nintendo's sound chip on a line (32 kHz, BRR grit, soft gaussian highs);
  `snes 1` at the top of the song puts every line and the drums through it. For a retro game sound
  built from free samples (never use ripped game audio in a song meant to ship).
- `humanize N` (0-1; song-wide, or inside a section for that section) moves notes and hits a few
  milliseconds off the grid and varies their touch. 0.2-0.4 sounds played rather than programmed.
- Use these: phrases that rise and fall in loudness, a quiet first statement of a theme, a crescendo
  into the climax, accents on the beat. Unmarked music at one level sounds like MIDI.

## Game music: states and intensity layers
Songs for games are played by salt's game player: each section is a game state that loops until the
game switches (on the next bar line), and `layer N` (0-9) after an instrument or drum name marks parts
that come in only when the game raises the intensity to N: `strings layer 1 p w1 & 3 & 5 |`,
`kick layer 2 "x...x..."`. Untagged parts always play. A bare `layer N` line in a section tags the lines
after it. Write game sections as loops (whole bars, ending where the start can follow), keep layer 0
calm and complete on its own, and add tension in layers 1-2 (pulse, percussion, brass).
Short stinger sections (1-2 bars) can be played on top.

Rules let the song decide what to play, so the game only reports what happens. Outside the sections:
```salt
event hit                       // the game calls trigger("hit")
counter alarm                   // a whole number the song keeps
cue drop                        // the song tells the game (take_cues)
group calm = day, day_b
choose at bar                   // the state: the first line that holds wins, checked after everything
  combat if danger at least 0.6 held 1 bar
  pick day, day_b               // one at random
end
on hit at most once per beat: stinger thud, add alarm 1
when alarm at least 3: cue drop, intensity 2 over 1 bar
on enter combat: stinger roar at bar
on bar 9 in buildup: cue drop
every 8 bars in calm if chance 0.25: stinger bird at bar
when not hit within 4 bars and in combat: go searching at end
```
Triggers: `when <condition>` (turns true), `on <event>`, `on enter|leave <section>`, `on bar N in
<section>`, `every N bars|beats [in <section>]`; then `if <condition>` and `at most once per beat|bar`.
Conditions joined by `and`, each may start with `not`: `<param> above|below|at least|at most x`,
`<counter> is|above|below|at least|at most n`, `in <section or group>`, `intensity above|below x`,
`<event> within N bars|beats|seconds`, `chance p` (not in `when` or `choose`), `held <time>` at the end.
Actions after `:`, separated by commas (or on the lines below, closed by `end`): `go <section> [at
now|beat|bar|end] [fade T] [then <section>] [restart]`, `then <section>`, `stinger <section> [at ...]`,
`pick a, b` in place of a section, `intensity x [over T]`, `stop [at ...] [over T]`, `set|add <counter>
n`, `cue <name>`. Times take units (`2 bars`, `1 beat`, `1.5 s`). `go X` while X plays does nothing.
game_music's action "event" triggers an event; game_status shows the counters, cues and what the rules
did. Rules only name the song's own sections. The web player (SaltMusic) runs them too: trigger,
setCounter, takeCues.

## Music the game plays live (and which samples may ship)
A game can play a song note by note while it runs with salt's real-time player
(`salt::realtime::Player`, in a Rust game with `salt-lang` as a dependency, default-features = false):
```rust
let compiled = salt::driver::compile_with(&text, Some(folder), false, Some(name), true);
let levels = salt::realtime::Levels::measure(&compiled.song, 48_000, true); // once; cache it
let player = salt::realtime::Player::with_levels(&compiled.song, 48_000, levels, true);
player.fill(&mut buffer, 2); // from the audio callback; never blocks
player.go_to("battle")?; player.set_speed(1.1); player.set_transpose(2);
player.set_gain("strings", 0.0, 1.5)?; player.mute("snare", true)?; // lines by name; drums by drum
let edited = salt::realtime::Performance::new(&new_song, 48_000, levels, true);
player.replace(edited, true); // an edit swaps in at the next bar line
```
Live music carries its samples inside the game, so it may use only instruments marked [ships] in
instrument_catalog (the `ship_*` set: FreePats and MuseScore_General, small, and in listening tests as
good as Logic's library), built-in sounds or synth patches. Logic, GarageBand, Ableton, Decent Sampler libraries, Sonatina,
sample CDs and the user's own SoundFonts are for music rendered to a WAV (a menu theme, a trailer): the WAV is the composition,
which their licenses allow; the raw samples are not. Never use ripped game audio in anything that ships.
MuseScore_General is MIT: the game's credits must carry its license notice. `snes 1` gives the shippable
set a cartridge sound.

## Melodic instruments
{waves}
Write the instrument first: `harp e1 e3 e5 e8`. Settings may follow it, before the notes:
`bass octave 1 volume 0.8 h1 h5`. Default octaves: bass, sub and upright 2; guitar and overdrive 3;
celesta, bell, flute and vibes 5; others 4. Notes outside C0-C9 are an error.
`synth <instrument> ...` also works, and plain `synth q1 q3` uses the section's `wave` (default piano).
For sounds of your own (supersaws, acid basses, plucks, wobbles, lasers) write a synth patch (below).
`808` is a sub-bass with a long decay (default octave 1) for trap and hip hop: `808 q.1 q1 ~ q.8`.
Roles: bass/sub/upright/808 for bass lines; epiano/piano/organ/guitar/harpsichord for chords;
lead/sax/flute/brass/overdrive/square for melodies; strings/pad/choir for sustained chords;
celesta/bell/vibes/marimba/harp/pluck for sparkle and arpeggios.

Statements that set the voice for following lines (inside a section they last until `end_section`,
outside a section they set the song default): `scale`, `octave N` (0-8), `transpose N` (semitones, -48..48), `wave <instrument>`, `volume N` (0-2).

## Synth patches: your own electronic sounds
Salt's synthesizer makes a sound from oscillators, a filter and envelopes, with no samples, so it ships
in games like the built-in sounds. Declare a patch before the sections, then play it by name like any
instrument (`acid octave 2 e1 e1 e8 e1`; also in `then` lines and phrases):
```salt
patch acid
  osc saw                                   // sine, triangle, saw, square, pulse or noise
  osc square octave -1 level 0.4            // octave, semitones, cents, level (0-4), width (pulse, 0.05-0.95)
  unison 5 detune 20                        // voices per oscillator (1-9), cents between the outer two
  filter lowpass 400 resonance 0.75 slope 24 keytrack 0.3   // lowpass, highpass or bandpass at Hz; slope 12 or 24
  filter_envelope amount 3500 decay 0.18 sustain 0 velocity 0.6   // Hz it opens by; attack, decay, sustain, release
  envelope attack 0.002 decay 0.3 sustain 0.6 release 0.08        // the level (a line's attack/release still win)
  pitch_envelope semitones 12 decay 0.05    // starts that far off and falls into the note (kicks, zaps)
  lfo cutoff rate 0.25 depth 900 shape triangle   // pitch (cents), cutoff (Hz), volume (0-1) or width; delay N
  drive 0.35                                // saturation after the filter, 0-1
end_patch
```
An lfo's shape is sine, triangle, square, saw or random; its rate is in Hz (at 120 bpm, 2 Hz is once a
beat). Starting points: a supersaw is `osc saw`, `unison 7 detune 35`, `envelope attack 0.15 sustain 0.85
release 0.6` and `filter lowpass 2500`; a pluck is `envelope attack 0 decay 0.2 sustain 0` with
`filter_envelope amount 3000 decay 0.15`; a wobble bass is `filter lowpass 300 resonance 0.5` with
`lfo cutoff rate 2 depth 1200`; a laser is `osc pulse width 0.25` with `pitch_envelope semitones 24 decay 0.12`.

## Drum kit
{drums}
Aliases: tom1/tom2/tom3, floor_tom, openhat, hi_hat, sidestick, crash_cymbal, ...
- Pattern string: `ride "x.x.x.x.|x.x.xxx.|"`. `x` is a normal hit, `X` an accent, `o` a ghost note
  (with a sampled kit these pick the kit's loud and soft recordings, not just louder or softer copies). Each bar's steps divide it evenly (8 chars = eighths in 4/4,
  12 = triplet eighths, 16 = sixteenths, 6 = eighths in 6/8). Bars split with `|`.
- Beat list: `kick @ 1, 3`, `hihat @ 1:8` (range), `snare @ 2 & 4`. Beats count the time signature's beat
  (quarters in 4/4 and 3/4, eighths in 6/8) unless `division N` sets N steps per bar.
- Your own sounds: `sample gong = "/abs/path/gong.wav"` then `gong @ 1` or `gong "x..."`.

## Scales
Root C D E F G A B, then optional `b` (flat) or `s` (sharp), then a mode, with or without `_`:
`CMajor`, `AMinor`, `Fs_minor`, `Bb_dorian`, `E_phrygian`, `D_harmonic_minor`.
Modes: {modes}.

## Phrases: write a motif once, reuse and develop it
```salt
phrase hook  = q5 e5 e8 q7 q5 | q6 e5 e3 h1 |
phrase beat  = "x.....x.x......."
phrase fill  = "....x...x.x.xxxx"
section a
  lead  hook hook+2          // +N moves the phrase up N scale degrees (a sequence), -N down
  lead  octave 4 volume 0.4 hook-2 hook   // a harmony line a third below
  kick  beat*7 fill          // drum patterns chain bar after bar; *N repeats
end_section
```
Use phrases for A/B/A' structure: the same melody in a new section, moved, answered, or harmonised.
Melodic lines do not repeat on their own, so a phrase with `*N` is how to fill long sections.

## Your own sampled instruments
```salt
instrument grand = "/Library/Application Support/Logic/Sampler Instruments/01 Acoustic Pianos/Steinway Grand Piano 2.exs"
instrument pads  = "~/Samples/MyPad.sfz"        // SFZ, a folder of samples named by note, or one audio file
instrument harp_ = "~/Samples/Font.sf2#Harp"    // a SoundFont preset, by name (or part of it) or #bank:program
instrument felt  = "~/Documents/Decent Sampler/Felt Piano/Felt Piano.dspreset" or piano  // Decent Sampler
instrument keys  = "~/Music/Ableton/User Library/Presets/Instruments/Sampler/Keys.adv" or piano // Ableton Sampler/Simpler
sample snare     = "~/Samples/Font.sf2#Snare"   // one sound from a preset, as a drum
drumkit "/Library/Application Support/Logic/Sampler Instruments/03 Drums & Percussion/04 Drum Kit Designer/Drum Kit Designer/Stereo/SoCal Kit.exs"
section a
  grand q1 & 3 & 5 h5 |      // a sampled instrument works like a built-in one (default octave 4)
end_section
```
SoundFonts (.sf2, and compressed .sf3) hold many presets: find_instruments lists each as `file.sf2#Preset`
(salt decodes .sf3 itself, on every platform). Ableton's Drum Racks and synths, Kontakt and other locked
libraries cannot load. A GM SoundFont's drum
kit (usually bank 128) works with `drumkit "file.sf2#128:0"`. `drumkit` replaces the built-in drums with a kit mapped the General MIDI way (kick 36, snare 38, hats 42/46,
toms 43/47/48, crash 49, ride 51). A second `drumkit` line fills in drums the first kit lacks (e.g. a shaker
or cowbell). `sidechain 0.2` (0-1, song-wide) ducks the music under the kick so the low end stays clear.
Free libraries (if the user ran scripts/fetch-samples.sh) live in ~/Music/salt-samples: VSCO-2-CE (orchestra,
`GM-StylePerc.sfz` percussion), SalamanderGrandPiano (`... or piano tune -7`) and Sonatina. Call find_instruments to see what is installed. For Logic orchestral
instruments prefer the "Legato" variants for sustained lines.
Always give sampled instruments a built-in fallback: `instrument grand = "..." or piano`. Add `tune N` (cents,
-100..100) when a library is not at A440, e.g. `... or piano tune -12` for Logic's Steinway. Then the song also
plays where the samples are missing, and `samples: false` (play_song, render_song, check_song) gives the
samples-free version. A missing drumkit only warns; the built-in drums take over.

## Errors
Errors give the file, line and column, underline the problem and usually say how to fix it
(`= help: Did you mean 'celesta'?`, `Add 0.5 beats to this bar`). Fix them in order; after a typo,
salt carries on as if you had written the suggestion, so later errors are real.

## Song structure
- `section name` ... `end_section` (any word works as a name). Inside a section, `bpm`, `time_signature`,
  `division`, `swing` and `loop N` apply to it only.
- `play a, b*2, c` sets the order. `loop N` outside sections repeats the whole song. Songs are limited to 30 minutes.
- `var x = 100` then `bpm x`; `print "text"` and `print x and y` write to the output.

## Genre recipes
- Disco 115-125 bpm: kick "x...x...x...x...", open_hat on offbeats, clap on 2 and 4, octave-jumping bass
  in eighths (e1 e8), strings holding chords, guitar chords on the offbeats.
- Rock 110-150 bpm: overdrive power chords (1 & 5 & 8) in eighths, bass doubling roots, kick/snare backbeat,
  crash on the first beat of a chorus, tom fill in the last bar.
- Jazz: swing 0.62-0.68, ride "x.xxx.xx", hihat on 2 and 4, walking upright bass in quarters with chromatic
  approach notes (4s, 5s), epiano comping with 7th chords, sax or vibes melody.
- Classical: no drums, harpsichord or piano in two voices, strings/flute colour, 3/4 minuets, accidentals to modulate.
- Chiptune 130-170 bpm: square arpeggios in sixteenths, triangle bass, square lead, simple drum patterns.
- Lo-fi 70-90 bpm: swing 0.55-0.6, epiano 7th/9th chords as whole notes, lazy kick, snare on 3, ghosted hats.
- Game loops: whole numbers of bars, render with loop: true. Fantasy: harmonic_minor or lydian, celesta, harp, choir.

## Drums and bass first: everything else rides on them
- Write the kick pattern first, then put the bass notes where the kick hits (lo-fi kick "x......x..x....."
  with bass `q.1 s_ s1 e_ e5 q_`). Kick and bass together make the groove; the rest decorates it.
- One part below C3 at a time: the bass owns the low end. Chords sit at octave 3 or higher, and the cellos
  or left-hand piano drop out when the bass plays.
- Snare and clap on the backbeat with accents (`X`), ghost notes (`o`) between them, a fill on the last
  bar of each 4- or 8-bar phrase, and a crash on the first beat of a new section.
- Move the bass at the end of a phrase: an approach note or a slide (`e7 ~ e10`) into the next chord.

## A bass line with character (city pop, fusion, funk, anime openings)
"Solid bass work" means a fingerstyle line that sings, not roots in eighths. Write it in
two-bar cells, one call bar and one answer bar per chord (degrees here in D minor at `octave 1`, where
8 = D2 and 15 = D3):
```salt
phrase bx_dm = q.8 s_ s12 s15 s_ s16 s15 s12 e_ s6 |   // call: hold the root, climb fifth-octave-9th, push the next root (Bb) in early
phrase by_bb = s_ s6 s8 s10 e13 s12 s10 e8 q._ |       // answer: a short climb, then a beat and a half of air
phrase gx_dm = q._ s12 e_ s16 q._ |                    // ghost notes in the call bar's gaps
section a
  bass_  octave 1 mf bx_dm by_bb
  ghost  octave 1 volume 2 release 0.03 gx_dm w_ |     // `ghost`: a second instrument with the same bass file
end_section
```
- The call bar's last sixteenth is the next chord's root, played early: that push is the groove.
- The answer bar leaves space at its end; the space is what makes the busy bars feel good.
- Approach each new chord by a semitone from below or above (`s4s` before A, `s7s` before D).
- Busier call bars for the second half of a section (`e8 s_ s8 s15 s_ s8 s12 s15 s16 e15 s_ s12 s_ s6`),
  a chromatic run to the octave at phrase ends (`s10 s11 s12 s13 s14 s14s s15`), and in a breakdown give
  the bass the tune.
- Lock it to the kick: the kick on the beats where the bass holds or pushes ("x.....x...x.....").
- Logic's Studio Bass (instrument_catalog: finger_bass) is the instrument for it; set its line's
  dynamics, and check with mix_levels that it sits 1-5 dB under the tune and the ghosts 12-20 dB under it.

## Intros that build
In listening tests an intro that only states the tune on one soft instrument sounded weak; what worked: start
with the tune looping quietly (Rhodes or piano) over a sparse bass, then add hats and the bass groove,
then pads swelling and the kick, so the first full statement of the theme (a new lead instrument, the
whole band) arrives as an arrival. 8 + 8 bars at 120 bpm. Save the music box or solo colour for the ending.

## Leave space in the arrangement
check_song warns (lines starting "Arrangement:") when a section crowds itself:
- six or more parts playing at once (aim for 3-5: drums, bass, chords, one melody, maybe one colour);
- two parts below C3 at the same time;
- two parts in the same register doing different things (move one an octave, or drop it);
- a melody that never rests for a full beat in 8+ bars (melodies need breaths: `h_` or `q_` between phrases);
- every section using the same instruments (bring parts in and out: intro sparse, breakdown thin, last A full).
Fix these before playing: in listening tests the best-rated songs had the fewest parts and the most rests.

## What listening tests found
Liked: a catchy hook with a dotted push and a leap; a driving bass locked with the drums; city-pop /
anime-opening energy; dynamics that change over a song; a change of tempo or feel near the end; a
balance where every part can be heard.
Disliked (analyze_song flags most of these): forgettable melodies and sections that stay static ("the
beats change between sections but not within them": vary drum patterns inside a section too); leads that
grate (a thin pan flute, a clean electric guitar as a rock lead, the built-ins analyze_song lists);
strings that overpower; a climax or ending that jumps out too loud; drum hits that stop short; bass and
drums that do not interact; an intro that only plays the tune once on a soft instrument.

## What makes it sound good (from listening tests)
- Structure, not loops: intro, A, B, A' (varied), C/bridge, a lifted final A (e.g. `scale` up a step in that section), outro.
- Leave space: rests in melodies, sparse intros, a breakdown; not every instrument plays all the time.
- Vary repeats: drum fills on the last bar of a phrase, bass that moves, harmony lines on the second A.
- Short catchy motifs, repeated and developed (phrase+N), beat busy wall-to-wall notes.
- Build towards something: a song needs an arc, not only sections. State the theme quietly, add parts
  and raise the dynamics across the middle (rising sequences, hairpins), reach a climax (the loudest,
  fullest section, often the theme up a step), then resolve.
"#,
        waves = Wave::names().join(", "),
        drums = music::drum_names().join(", "),
        modes = Scale::mode_names().iter().filter(|m| !matches!(**m, "ionian" | "aeolian")).cloned().collect::<Vec<_>>().join(", "),
    )
}

/// The message a panic carried, for an error the client can show.
fn panic_text(panic: &Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example_song() -> String {
        let text = reference();
        let start = text.find("```salt").unwrap() + "```salt".len();
        let end = start + text[start..].find("```").unwrap();
        text[start..end].to_string()
    }

    #[test]
    fn test_reference_example_compiles() {
        let compiled = driver::compile(&example_song(), None, false);
        assert!(compiled.ok(), "{}", compiled.errors.join("\n\n"));
        assert_eq!(compiled.song.arrangement(), vec!["intro", "groove", "groove", "intro"]);
    }

    #[test]
    fn test_catalog_names_compile_without_the_library() {
        // Every catalog name is valid wherever the song is compiled: missing samples fall back.
        for name in ["flute_solo", "finger_bass", "ship_piano", "ship_flute", "violins"] {
            let source = format!("@salt 1\ninstrument x = {}\nsection a\n  x wC4 |\nend\n", name);
            let compiled = driver::compile(&source, None, false);
            assert!(compiled.ok(), "{}: {}", name, compiled.errors.join("\n\n"));
        }
    }

    #[test]
    fn test_every_example_compiles() {
        for (genre, _, source) in EXAMPLES {
            // samples off: the examples must work on machines without the libraries
            let compiled = driver::compile_with(source, None, false, None, false);
            assert!(compiled.ok(), "{}: {}", genre, compiled.errors.join("\n"));
            let problems: Vec<&String> = compiled.warnings.iter().filter(|w| !w.starts_with("Arrangement:")).collect();
            assert!(problems.is_empty(), "{}: {:?}", genre, problems);
        }
        assert!(examples(&json!({})).unwrap().contains("jazz"));
        assert!(examples(&json!({"genre": "Jazz"})).unwrap().contains("swing 0.66"));
        assert!(examples(&json!({"genre": "trap"})).unwrap().contains("808"));
        assert!(examples(&json!({"genre": "polka"})).is_err());
    }

    #[test]
    fn test_protocol_handshake_and_tools() {
        let mut server = Server { player: None, url: None, game: None };
        let init =
            server.handle(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}})).unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "salt");
        assert!(server.handle(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).is_none());
        let tools = server.handle(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).unwrap();
        let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            vec![
                "salt_reference",
                "song_examples",
                "plan_song",
                "compose_song",
                "find_instruments",
                "check_song",
                "analyze_song",
                "show_notes",
                "mix_levels",
                "check_tuning",
                "setup_samples",
                "instrument_catalog",
                "play_song",
                "control_player",
                "player_status",
                "render_song",
                "game_music",
                "listen_audio",
                "record_melody",
                "export_song",
                "export_midi",
                "import_midi"
            ]
        );
    }

    #[test]
    fn test_song_tempo_is_read_from_the_top() {
        assert_eq!(song_tempo("@salt 1\nbpm 104\nkey F minor\nsection a\n  bpm 90\nend"), Some(104.0));
        assert_eq!(song_tempo("tempo 92.5\n"), Some(92.5));
        assert_eq!(song_tempo("section a\n  bpm 90\nend"), None);
    }

    #[test]
    fn test_check_and_render_tools() {
        let mut server = Server { player: None, url: None, game: None };
        let bad = server
            .handle(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "check_song", "arguments": {"source": "section a\nkik @ 1\nend_section"}}}))
            .unwrap();
        assert_eq!(bad["result"]["isError"], false);
        assert!(bad["result"]["content"][0]["text"].as_str().unwrap().contains("Did you mean 'kick'?"));

        let out = std::env::temp_dir().join(format!("salt_mcp_test_{}.wav", std::process::id()));
        let reply = server
            .handle(json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "render_song", "arguments": {
                "source": "bpm 120\nsection a\nkick \"x.x.\"\npiano q1 q3 q5 q8 |\nend_section", "output": out.to_string_lossy(), "loop": true}}}))
            .unwrap();
        assert_eq!(reply["result"]["isError"], false, "{}", reply);
        let reader = hound::WavReader::open(&out).unwrap();
        assert_eq!(reader.duration(), 2 * 44_100); // one 4/4 bar at 120 bpm, exact for a loop
        let _ = std::fs::remove_file(out);
    }

    #[test]
    fn test_listen_audio_hears_a_render() {
        let mut server = Server { player: None, url: None, game: None };
        let dir = std::env::temp_dir().join(format!("salt_mcp_listen_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("tune.wav");
        let mut call = |name: &str, args: Value| {
            server.handle(json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": name, "arguments": args}})).unwrap()
                ["result"]
                .clone()
        };
        let rendered = call(
            "render_song",
            json!({"source": "bpm 100\nsection a\n  flute qC5 E5 G5 E5 | hD5 hC5 |\nend_section", "output": wav.to_string_lossy(), "samples": false}),
        );
        assert_eq!(rendered["isError"], false, "{}", rendered);
        let sketch = dir.join("tune.slt");
        let heard = call(
            "listen_audio",
            json!({"path": wav.to_string_lossy(), "mode": "melody", "bpm": 100, "instrument": "flute", "output": sketch.to_string_lossy()}),
        );
        assert_eq!(heard["isError"], false, "{}", heard);
        let text = std::fs::read_to_string(&sketch).unwrap();
        assert!(text.contains("qC5 E5 G5 E5 | hD5 C5 |"), "{}", text);
        // It does not write over a file, or write anything but .slt.
        let again = call("listen_audio", json!({"path": wav.to_string_lossy(), "mode": "melody", "output": sketch.to_string_lossy()}));
        assert_eq!(again["isError"], true, "{}", again);
        let wrong = call("listen_audio", json!({"path": wav.to_string_lossy(), "output": dir.join("x.wav").to_string_lossy()}));
        assert_eq!(wrong["isError"], true, "{}", wrong);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn test_render_writes_only_wav_files() {
        let mut server = Server { player: None, url: None, game: None };
        let dir = std::env::temp_dir().join(format!("salt_mcp_wav_only_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let song = dir.join("song.slt");
        std::fs::write(&song, "bpm 120\nsection a\n  piano q1 q3 q5 q8 |\nend_section\nplay a\n").unwrap();
        for output in [song.clone(), dir.join("song.mp3"), dir.join("song")] {
            let reply = server
                .handle(json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "render_song", "arguments": {
                    "path": song.to_string_lossy(), "output": output.to_string_lossy(), "samples": false}}}))
                .unwrap();
            assert_eq!(reply["result"]["isError"], true, "{}", reply);
        }
        assert!(std::fs::read_to_string(&song).unwrap().starts_with("bpm 120"), "the song is untouched");
        assert!(!dir.join("song.mp3").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_songs_are_never_written_through_a_symbolic_link() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("salt_mcp_links_{}", std::process::id()));
        let outside = dir.join("outside");
        let songs = dir.join("songs");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&songs).unwrap();
        let victim = outside.join("victim.txt");
        std::fs::write(&victim, "keep me").unwrap();
        let mut server = Server { player: None, url: None, game: None };
        let mut call = |name: &str, args: Value| {
            server.handle(json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": name, "arguments": args}})).unwrap()
                ["result"]
                .clone()
        };
        let song = "section a\n  sine q1 q3 h5 |\nend_section\nplay a";

        // A song path that links to another file: refused, and that file is untouched.
        let linked = songs.join("song.slt");
        symlink("../outside/victim.txt", &linked).unwrap();
        let mid = songs.join("song.mid");
        let reply = call("export_midi", json!({"source": song, "path": linked, "output": mid, "samples": false}));
        assert_eq!(reply["isError"], true, "{}", reply);
        assert!(reply["content"][0]["text"].as_str().unwrap().contains("symbolic link"), "{}", reply);
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");

        // A link to a file that is not there yet: a new song is not created through it.
        let missing = outside.join("planted.txt");
        let dangling = songs.join("new.slt");
        symlink(&missing, &dangling).unwrap();
        let reply = call("compose_song", json!({"words": "jazz", "seed": 1, "path": dangling}));
        assert_eq!(reply["isError"], true, "{}", reply);
        assert!(!missing.exists());

        // Nor a MIDI file over a link, even with overwrite.
        let mid_link = songs.join("linked.mid");
        symlink(&victim, &mid_link).unwrap();
        let reply = call("export_midi", json!({"source": song, "output": mid_link, "overwrite": true, "samples": false}));
        assert_eq!(reply["isError"], true, "{}", reply);
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");

        // A plain path still works.
        let reply = call("compose_song", json!({"words": "jazz", "seed": 1, "path": songs.join("plain.slt")}));
        assert_eq!(reply["isError"], false, "{}", reply);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_idle_status_and_empty_sources() {
        let mut server = Server { player: None, url: None, game: None };
        let mut call = |name: &str, args: Value| {
            server.handle(json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": name, "arguments": args}})).unwrap()
                ["result"]
                .clone()
        };
        let status = call("player_status", json!({}));
        assert_eq!(status["isError"], false, "{}", status);
        assert!(status["content"][0]["text"].as_str().unwrap().contains("play_song"));
        for action in ["choose", "download"] {
            let reply = call("setup_samples", json!({"action": action}));
            assert_eq!(reply["isError"], true, "{} with no sources: {}", action, reply);
        }
        let none = call("find_instruments", json!({"query": "no-such-instrument-anywhere"}));
        assert!(none["content"][0]["text"].as_str().unwrap().contains("No instruments match"), "{}", none);
    }

    #[test]
    fn test_render_part_of_a_song_and_export_it() {
        let dir = std::env::temp_dir().join(format!("salt-mcp-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let song = "section a\n  sine octave 4 q1 q3 h5 |\n  square layer 1 octave 5 h5 h3 |\nend_section\nsection b\n  sine octave 4 w1 |\nend_section\nplay a, b";
        let mut server = Server { player: None, url: None, game: None };
        let mut call = |name: &str, args: Value| {
            server.handle(json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": name, "arguments": args}})).unwrap()
                ["result"]
                .clone()
        };
        let text = |reply: &Value| reply["content"][0]["text"].as_str().unwrap().to_string();

        // One section, and one layer's stem.
        let wav = dir.join("a-layer1.wav");
        let reply = call("render_song", json!({"source": song, "output": wav, "sections": ["a"], "layer": 1}));
        assert_eq!(reply["isError"], false, "{}", reply);
        assert!(text(&reply).contains("sections a, only the parts in layer 1"), "{}", reply);
        assert!(wav.exists());
        for (args, wanted) in [
            (json!({"sections": ["chorus"]}), "No section named 'chorus'"),
            (json!({"sections": "a"}), "list of section names"),
            (json!({"layer": 3}), "layers used are 0, 1"),
            (json!({"sections": ["b"], "layer": 1}), "No part plays in layer 1"),
            (json!({"layer": 1.5}), "whole number"),
            (json!({"layer": "one"}), "must be a number"),
        ] {
            let mut args = args;
            args["source"] = json!(song);
            args["output"] = json!(dir.join("x.wav"));
            let reply = call("render_song", args.clone());
            assert_eq!(reply["isError"], true, "{}: {}", args, reply);
            assert!(text(&reply).contains(wanted), "{}: {}", args, reply);
        }

        // Export: a stem per section and layer, and song.json.
        let out = dir.join("export");
        let reply = call("export_song", json!({"source": song, "output": out, "samples": false}));
        assert_eq!(reply["isError"], false, "{}", reply);
        for file in ["a-layer0.wav", "a-layer1.wav", "b-layer0.wav", "song.json"] {
            assert!(out.join(file).exists(), "{} missing: {}", file, reply);
        }
        // Again into the same folder is fine; over someone else's song.json is not.
        assert_eq!(call("export_song", json!({"source": song, "output": out}))["isError"], false);
        let theirs = dir.join("theirs");
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::write(theirs.join("song.json"), "{\"title\": \"my song\"}").unwrap();
        let reply = call("export_song", json!({"source": song, "output": theirs}));
        assert_eq!(reply["isError"], true, "{}", reply);
        assert_eq!(std::fs::read_to_string(theirs.join("song.json")).unwrap(), "{\"title\": \"my song\"}");
        assert_eq!(call("export_song", json!({"source": song, "output": wav}))["isError"], true, "a file is not a folder");

        // MIDI: out to a file and back into a song, never over another file or song.
        let mid = dir.join("song.mid");
        let reply = call("export_midi", json!({"source": song, "output": mid, "samples": false}));
        assert_eq!(reply["isError"], false, "{}", reply);
        assert!(std::fs::read(&mid).unwrap().starts_with(b"MThd"));
        assert_eq!(call("export_midi", json!({"source": song, "output": wav}))["isError"], true, "not over a WAV");
        assert_eq!(call("export_midi", json!({"source": song, "output": mid}))["isError"], false, "over its own MIDI file");
        let daw = dir.join("daw.mid");
        std::fs::write(&daw, b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0").unwrap();
        assert_eq!(call("export_midi", json!({"source": song, "output": daw}))["isError"], true, "not over a DAW's MIDI file");
        assert_eq!(std::fs::read(&daw).unwrap().len(), 14);
        assert_eq!(call("export_midi", json!({"source": song, "output": daw, "overwrite": true}))["isError"], false);
        // A song is written only to a .slt file.
        let reply = call("check_song", json!({"source": song, "path": dir.join("notes.txt")}));
        assert!(reply["isError"] == true || !dir.join("notes.txt").exists(), "{}", reply);
        let reply =
            call("render_song", json!({"source": song, "path": dir.join("notes.txt"), "output": dir.join("x.wav"), "samples": false}));
        assert_eq!(reply["isError"], true, "{}", reply);
        assert!(!dir.join("notes.txt").exists());
        let slt = dir.join("back.slt");
        let reply = call("import_midi", json!({"midi": mid, "path": slt}));
        assert_eq!(reply["isError"], false, "{}", reply);
        assert!(text(&reply).contains("section a") && std::fs::read_to_string(&slt).unwrap().contains("play a"), "{}", reply);
        assert_eq!(call("import_midi", json!({"midi": mid, "path": slt}))["isError"], true, "not over a song");
        assert_eq!(call("import_midi", json!({"midi": wav}))["isError"], true, "a WAV is not MIDI");

        // Game music: nothing to control before a load, and a broken song never opens the audio device.
        let reply = call("game_music", json!({"action": "intensity", "value": 3}));
        assert!(reply["isError"] == true && text(&reply).contains("load"), "{}", reply);
        let reply = call("game_music", json!({"action": "load", "source": "section a\n  nosuchsound q1\nend_section"}));
        assert_eq!(reply["isError"], true, "{}", reply);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_analysis_tools() {
        let mut server = Server { player: None, url: None, game: None };
        let song = "scale C_major\nsection a\n  flute octave 5 q5 q3 h1 | q2 q3 h_ |\n  strings octave 3 w1 & 3 & 5 | w5 & 7 & 9 |\n  bass octave 2 w1 | w5 |\nend_section\nplay a";
        let call = |server: &mut Server, name: &str, args: Value| {
            server.handle(json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": name, "arguments": args}})).unwrap()
                ["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let report = call(&mut server, "analyze_song", json!({"source": song, "samples": false}));
        assert!(report.contains("ARC") && report.contains("chords: C | G") && report.contains("sounds in "), "{}", report);
        let notes = call(&mut server, "show_notes", json!({"source": song, "section": "a", "samples": false}));
        assert!(notes.contains("G5@1  E5@2  C5@3x2"), "{}", notes);
        let catalog = call(&mut server, "instrument_catalog", json!({}));
        assert!(catalog.contains("Avoid them"), "{}", catalog);
        let tools = server.handle(json!({"jsonrpc": "2.0", "id": 10, "method": "tools/list"})).unwrap();
        let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        for t in ["analyze_song", "show_notes", "check_tuning", "instrument_catalog"] {
            assert!(names.contains(&t), "{:?}", names);
        }

        // A brief: plan_song drafts one, check_song and analyze_song check the song against it.
        let plan = call(&mut server, "plan_song", json!({"words": "a slow 70 bpm lofi loop for a game menu"}));
        assert!(plan.contains("tempo 70") && plan.contains("song_examples lofi") && plan.contains("brief \"a slow"), "{}", plan);
        let briefed = format!("brief \"something gentle\"\n  tempo 90\n  lead flute\n  climax a // chosen\nend_brief\n{}", song);
        let checked = call(&mut server, "check_song", json!({"source": briefed, "samples": false}));
        assert!(checked.contains("BRIEF \"something gentle\"") && checked.contains("!  tempo"), "{}", checked);
        let report = call(&mut server, "analyze_song", json!({"source": briefed, "samples": false}));
        assert!(report.starts_with("BRIEF") && report.contains("ok climax") && report.contains("ARC"), "{}", report);

        // The composer: genres by part, the same song for the same seed, and a song that checks.
        let plan = call(&mut server, "plan_song", json!({"words": "bossa nova verses with a rock chorus"}));
        assert!(plan.contains("genres bossa nova (latin") && plan.contains("compose_song"), "{}", plan);
        let words = json!({"words": "bossa nova verses with a rock chorus", "seed": 7});
        let composed = call(&mut server, "compose_song", words.clone());
        assert!(composed.contains("Genres: focus bossa nova, work classic rock, tension classic rock"), "{}", composed);
        assert_eq!(composed, call(&mut server, "compose_song", words));
        let source = &composed[composed.find("\n\n").unwrap() + 2..];
        let checked = call(&mut server, "check_song", json!({"source": source, "samples": false}));
        assert!(!checked.contains("error"), "{}", checked);
        assert!(call(&mut server, "compose_song", json!({})).contains("thrash metal"));
    }

    #[test]
    fn test_paths_read_only_salt_songs_and_renders_keep_other_wavs() {
        let dir = std::env::temp_dir().join(format!("salt-mcp-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut server = Server { player: None, url: None, game: None };
        let mut call = |name: &str, args: Value| {
            server.handle(json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": name, "arguments": args}})).unwrap()
                ["result"]
                .clone()
        };
        let text = |reply: &Value| reply["content"][0]["text"].as_str().unwrap().to_string();

        // Any file but a .slt one is refused before it is read.
        let notes = dir.join("notes.txt");
        std::fs::write(&notes, "bpm 120\n").unwrap();
        let reply = call("check_song", json!({"path": notes}));
        assert!(reply["isError"] == true && text(&reply).contains("must be a .slt file"), "{}", reply);
        // A secret saved as .slt is not quoted back in the errors.
        for (name, secret) in [
            ("env.slt", "AWS_SECRET_ACCESS_KEY=hunter2secret\nDB_PASSWORD=hunter2secret\n"),
            ("key.slt", "-----BEGIN KEY-----\nhunter2secret\n-----END KEY-----\n"),
            ("nul.slt", "bpm 120\nhunter2secret\0\n"),
        ] {
            let file = dir.join(name);
            std::fs::write(&file, secret).unwrap();
            let reply = call("check_song", json!({"path": file}));
            assert_eq!(reply["isError"], true, "{}: {}", name, reply);
            assert!(!text(&reply).contains("hunter2"), "{}: {}", name, reply);
        }
        // A song with a mistake still shows the faulty line.
        let song = dir.join("song.slt");
        std::fs::write(&song, "bpm 120\nsection a\n  kik x...\nend_section\nplay a\n").unwrap();
        let reply = call("check_song", json!({"path": song}));
        assert!(text(&reply).contains("3 |   kik x..."), "{}", reply);
        // Neither a FIFO (which would block) nor a file that is too large is read.
        #[cfg(unix)]
        {
            let fifo = dir.join("fifo.slt");
            let made = std::process::Command::new("mkfifo").arg(&fifo).status();
            if made.is_ok_and(|s| s.success()) {
                let reply = call("check_song", json!({"path": fifo}));
                assert!(reply["isError"] == true && text(&reply).contains("not a regular file"), "{}", reply);
            }
        }
        let big = dir.join("big.slt");
        std::fs::write(&big, "bpm 120\n".repeat(600_000)).unwrap();
        assert!(text(&call("check_song", json!({"path": big}))).contains("larger than"));

        // render_song replaces a WAV it wrote, and another only with overwrite: true.
        let good = "section a\n  sine octave 4 q1 q3 h5 |\nend_section\nplay a";
        let theirs = dir.join("theirs.wav");
        std::fs::write(&theirs, "not audio").unwrap();
        let reply = call("render_song", json!({"source": good, "output": theirs}));
        assert!(reply["isError"] == true && text(&reply).contains("overwrite"), "{}", reply);
        assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "not audio");
        assert_eq!(call("render_song", json!({"source": good, "output": theirs, "overwrite": true}))["isError"], false);
        let ours = dir.join("ours.wav");
        assert_eq!(call("render_song", json!({"source": good, "output": ours}))["isError"], false);
        assert_eq!(call("render_song", json!({"source": good, "output": ours}))["isError"], false, "its own render again");

        // export_song writes over its own stems, never over WAV files in a folder salt did not export to.
        let folder = dir.join("stems");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a-layer0.wav"), "keep me").unwrap();
        let reply = call("export_song", json!({"source": good, "output": folder}));
        assert!(reply["isError"] == true && text(&reply).contains("salt did not write"), "{}", reply);
        assert_eq!(std::fs::read_to_string(folder.join("a-layer0.wav")).unwrap(), "keep me");
        std::fs::remove_file(folder.join("a-layer0.wav")).unwrap();
        assert_eq!(call("export_song", json!({"source": good, "output": folder}))["isError"], false);
        assert_eq!(call("export_song", json!({"source": good, "output": folder}))["isError"], false, "over its own export");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
