//! One JSON record per prefix. Predictions go to stdout, never to Fish.
use anyhow::{Result, ensure};
use llmfish::{
    Backend, Context, Engine,
    profile::Profile,
    sources::{Catalog, Kind, history::History},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::{
    env,
    io::{self, BufRead, Write},
    time::Instant,
};

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

// Explicit replay-only fixtures. No lookup of local files or preferences.
fn attach(ctx: &mut Context, row: &Value) -> Profile {
    if let Some(old) = row["older"].as_array() {
        let older = old
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let mut index = History::default();
        index.refresh(&strings(&row["history"]), Some(&older), 10000);
        ctx.sources.history = Some(Arc::new(Mutex::new(index)));
    }
    if let Some(files) = row["manifests"].as_object() {
        let mut project = Catalog::default();
        for (name, text) in files {
            if let Some(text) = text.as_str() {
                project.manifest(name, text)
            }
        }
        ctx.sources.project = Arc::new(project);
    }
    for (field, kind) in [
        ("branches", Kind::Branch),
        ("current", Kind::Current),
        ("modified", Kind::Modified),
        ("nested", Kind::Nested),
        ("dirs", Kind::Directory),
    ] {
        let dst = if matches!(kind, Kind::Nested | Kind::Directory) {
            &mut ctx.sources.nested
        } else {
            &mut ctx.sources.git
        };
        for name in strings(&row[field]) {
            Arc::make_mut(dst).add(kind, &name);
        }
    }
    let examples = row["observations"]
        .as_array()
        .into_iter()
        .flatten()
        .map(strings)
        .collect::<Vec<_>>();
    Profile::simulated("/fixture", &strings(&row["history"]), &examples)
}

fn main() -> Result<()> {
    let path = env::args().nth(1);
    let features = path.as_deref() == Some("--features");
    let engine = Engine::load(match path.as_deref() {
        None
        | Some(
            "--features" | "--vectors" | "--mine" | "--choices" | "--sources" | "--enriched"
            | "--without-sources",
        ) => Backend::Compact,
        Some(
            "--teacher" | "--distribution" | "--trace" | "--fallback" | "--fallback-stats"
            | "--serial",
        ) => {
            let model = env::args_os()
                .nth(2)
                .ok_or_else(|| anyhow::anyhow!("missing model"))?
                .into();
            if matches!(path.as_deref(), Some("--fallback" | "--fallback-stats")) {
                Backend::Fallback(model)
            } else {
                Backend::Gguf(model)
            }
        }
        Some(p) => Backend::Gguf(p.into()),
    })?;
    // Recreate the old fallback without adding a legacy mode to the plugin.
    // Keep both sessions warm, but never prefill v5 before a compact miss.
    let serial = (path.as_deref() == Some("--serial"))
        .then(|| Engine::load(Backend::Compact))
        .transpose()?;
    let mut compact = serial.as_ref().map(Engine::session).transpose()?;
    let mut session = engine.session()?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    for row in io::stdin().lock().lines() {
        let data: Value = serde_json::from_str(&row?)?;
        let mut ctx = Context::from_parts(
            data["cwd"].as_str().unwrap_or("."),
            strings(&data["files"]),
            &strings(&data["history"]),
            data["screen"].as_str().unwrap_or(""),
            &data["status"].as_u64().unwrap_or(0).to_string(),
        );
        let line = data["line"].as_str().unwrap_or("");
        ensure!(!line.is_empty(), "missing prefix");
        if matches!(
            path.as_deref(),
            Some("--sources" | "--enriched" | "--without-sources")
        ) {
            let profile = if path.as_deref() == Some("--without-sources") {
                ctx.sources = Default::default();
                let mut history = strings(&data["history"]);
                history.truncate(1);
                let rows = data["observations"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(strings)
                    .collect::<Vec<_>>();
                Profile::simulated("/fixture", &history, &rows)
            } else {
                attach(&mut ctx, &data)
            };
            if path.as_deref() == Some("--sources") {
                serde_json::to_writer(&mut out, &ctx.sources.choices(&ctx, line))?;
                writeln!(out)?;
            } else {
                let start = Instant::now();
                let suffix = profile
                    .predict(line)
                    .or_else(|| session.predict(&ctx, line, || false))
                    .unwrap_or_default();
                writeln!(
                    out,
                    "{}",
                    json!([suffix, start.elapsed().as_nanos() as u64])
                )?;
            }
            continue;
        }
        if path.as_deref() == Some("--vectors") {
            ensure!(
                line.bytes().all(|b| matches!(b, b' '..=b'~')),
                "non-ASCII training command"
            );
            llmfish::compact::training_vectors(&ctx, line, &mut out)?;
            continue;
        }
        if path.as_deref() == Some("--mine")
            && let Some(model) = &engine.compact
        {
            let mut hits = ctx
                .matches(line)
                .map(|s| &s[line.len()..])
                .filter(|s| llmfish::context::safe_suffix(line, s));
            let hit = hits
                .next()
                .filter(|_| line.len() >= 8 && hits.next().is_none());
            let suffix = if llmfish::context::eligible(line) {
                hit.map(str::to_owned)
                    .or_else(|| model.baseline(&ctx, line, &|| false))
            } else {
                None
            };
            writeln!(out, "{}", json!([suffix.unwrap_or_default(), 0]))?;
            continue;
        }
        if path.as_deref() == Some("--choices")
            && let Some(model) = &engine.compact
        {
            serde_json::to_writer(&mut out, &model.choices(&ctx, line, &|| false))?;
            writeln!(out)?;
            continue;
        }
        if features && let Some(model) = &engine.compact {
            writeln!(out, "{}", json!(model.features(&ctx, line)))?;
            continue;
        }
        #[cfg(feature = "terllm")]
        if path.as_deref() == Some("--teacher") {
            writeln!(out, "{}", json!(session.teacher(&ctx, line)?))?;
            continue;
        }
        #[cfg(feature = "terllm")]
        if path.as_deref() == Some("--distribution") {
            writeln!(out, "{}", json!(session.teacher_distribution(&ctx, line)?))?;
            continue;
        }
        #[cfg(feature = "terllm")]
        if path.as_deref() == Some("--trace") {
            serde_json::to_writer(&mut out, &session.trace(&ctx, line)?)?;
            writeln!(out)?;
            continue;
        }
        if compact.is_none() {
            session.warm(&ctx);
        }
        let mut invoked = false;
        let start = Instant::now();
        let suffix = compact
            .as_mut()
            .and_then(|c| c.predict(&ctx, line, || false))
            .or_else(|| {
                session.predict_with_fallback_gate(
                    &ctx,
                    line,
                    || false,
                    || {
                        invoked = true;
                        true
                    },
                )
            })
            .unwrap_or_default();
        let ns = start.elapsed().as_nanos() as u64;
        if path.as_deref() == Some("--fallback-stats") {
            writeln!(out, "{}", json!([suffix, ns, invoked]))?;
        } else {
            writeln!(out, "{}", json!([suffix, ns]))?;
        }
    }
    Ok(())
}
