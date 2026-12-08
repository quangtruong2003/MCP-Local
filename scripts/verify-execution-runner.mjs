// Directly exercise Windows runner and Job Object code without linking Tauri.
import {mkdirSync,writeFileSync,copyFileSync} from "node:fs";
import {resolve,join} from "node:path";
import {spawnSync} from "node:child_process";
const root=resolve(".");
const dir=join(root,"target","execution-runner-check");
mkdirSync(join(dir,"src"),{recursive:true});
writeFileSync(join(dir,"Cargo.toml"),`[workspace]
[package]
name = "execution-runner-check"
version = "0.0.0"
edition = "2021"
[dependencies]
lc_core = {path="../../crates/core",package="core"}
serde = {version="1",features=["derive"]}
serde_json = "1"
windows = {version="0.62.2",features=["Win32_Foundation","Win32_Security","Win32_System_JobObjects","Win32_System_Threading","Win32_System_Registry"]}
[dev-dependencies]
tempfile="3"
`);
writeFileSync(join(dir,"src","lib.rs"),'#![allow(dead_code)]\n#[path="../../../src-tauri/src/process_job.rs"]\nmod process_job;\n#[path="../../../src-tauri/src/execution/mod.rs"]\nmod execution;\n');
copyFileSync(join(root,"Cargo.lock"),join(dir,"Cargo.lock"));
const result=spawnSync("cargo",["test","--manifest-path",join(dir,"Cargo.toml"),"--offline","--target-dir",join(root,"target"),"-j","1","--config","profile.dev.opt-level=0","--config","profile.dev.debug=0","--","--test-threads=1"],{cwd:root,stdio:"inherit"});
if(result.error)throw result.error;
process.exitCode=result.status??1;
