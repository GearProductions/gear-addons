//! A helper program: what an add-on of kind `helper` ships. `gear_addon::helper::serve` does
//! the protocol; the program only says who it is and answers its methods.
//!
//! The methods after `scale` exist for the tests of the application's side: a helper that
//! crashes, hangs, or writes something that is not an answer.

use gear_addon::helper::{bytes_to_f32, f32_to_bytes, serve, Buffer, Info};
use serde_json::{json, Value};

fn main() -> std::io::Result<()> {
    match std::env::args().nth(1).as_deref() {
        // a program that is not a helper at all
        Some("--noisy-start") => println!("Loading, please wait..."),
        // a program that never gets to answer
        Some("--slow-start") => std::thread::sleep(std::time::Duration::from_secs(60)),
        _ => {}
    }
    let info = Info {
        name: "example".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        slots: vec!["example.echo".into()],
    };
    serve(info, |call| match call.method {
        // the params come back as they are
        "echo" => Ok(call.params.clone()),

        // a buffer of 32-bit floats comes in a file of the session folder; every value times
        // `factor` goes out in another file
        "scale" => {
            let input: Buffer = serde_json::from_value(call.params["input"].clone()).map_err(|e| format!("input: {e}"))?;
            if input.dtype != "f32" {
                return Err(format!("scale takes f32, not {}", input.dtype));
            }
            let factor = call.params["factor"].as_f64().ok_or("factor is missing")? as f32;
            let values = bytes_to_f32(&call.read_buffer(&input)?);
            let scaled: Vec<f32> = values.iter().map(|v| v * factor).collect();
            call.event("progress", json!({ "done": scaled.len(), "of": scaled.len() }));
            let output = call.write_buffer("scaled.f32", "f32", &input.shape, &f32_to_bytes(&scaled))?;
            Ok(json!({ "output": output }))
        }

        "crash" => {
            eprintln!("example helper: about to fail on purpose");
            std::process::exit(3);
        }
        "sleep" => {
            std::thread::sleep(std::time::Duration::from_millis(call.params["ms"].as_u64().unwrap_or(0)));
            Ok(Value::Null)
        }
        "slow-with-events" => {
            for step in 0..4 {
                std::thread::sleep(std::time::Duration::from_millis(150));
                call.event("progress", json!({ "step": step }));
            }
            Ok(json!("done"))
        }
        "garbage" => {
            println!("WARNING: some library wrote on the standard output");
            Ok(Value::Null)
        }
        "wrong-id" => {
            println!("{}", json!({ "id": 9999, "result": null }));
            Ok(Value::Null)
        }
        other => Err(format!("unknown method {other}")),
    })
}
