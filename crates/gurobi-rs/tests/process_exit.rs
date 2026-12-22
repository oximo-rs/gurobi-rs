//! Processes must exit while environments and models are still held in thread-locals.
//! On Windows, freeing them during process exit used to deadlock.

use gurobi_rs::prelude::*;
use std::cell::RefCell;
use std::process::Command;
use std::time::{Duration, Instant};

const MODE: &str = "GUROBI_RS_PROCESS_EXIT_MODE";
const TIMEOUT: Duration = Duration::from_secs(30);

thread_local!(static MODEL: RefCell<Option<Model>> = const { RefCell::new(None) });

fn child(mode: &str) {
    match mode {
        "return" => drop(Model::new("m").unwrap()),
        "exit" => {
            Model::new("m").unwrap();
            std::process::exit(0);
        }
        "exit_from_thread" => std::thread::spawn(|| {
            Model::new("m").unwrap();
            std::process::exit(0);
        })
        .join()
        .unwrap(),
        "finished_thread" => std::thread::spawn(|| drop(Model::new("m").unwrap()))
            .join()
            .unwrap(),
        "thread_local_model" => {
            MODEL.with(|slot| *slot.borrow_mut() = Some(Model::new("m").unwrap()));
        }
        _ => panic!("unknown mode {mode}"),
    }
}

fn main() {
    if let Ok(mode) = std::env::var(MODE) {
        return child(&mode);
    }

    for mode in [
        "return",
        "exit",
        "exit_from_thread",
        "finished_thread",
        "thread_local_model",
    ] {
        let mut process = Command::new(std::env::current_exe().unwrap())
            .env(MODE, mode)
            .spawn()
            .unwrap();
        let start = Instant::now();
        let status = loop {
            if let Some(status) = process.try_wait().unwrap() {
                break status;
            }
            if start.elapsed() > TIMEOUT {
                process.kill().unwrap();
                panic!("{mode}: process did not exit");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(status.success(), "{mode}: {status}");
        println!("test {mode} ... ok");
    }
}
