// Exercise the production settings module without linking Tauri/WebView.
// Isolated manifest/lockfile under ignored target/; no live settings access.
import {mkdirSync,writeFileSync,copyFileSync} from "node:fs";
import {resolve,join} from "node:path";
import {spawnSync} from "node:child_process";
const root=resolve(".");
const dir=join(root,"target","settings-controller-check");
mkdirSync(join(dir,"src"),{recursive:true});
writeFileSync(join(dir,"Cargo.toml"),`[workspace]
[package]
name = "settings-controller-check"
version = "0.0.0"
edition = "2021"
[dependencies]
lc_core = {path="../../crates/core",package="core"}
serde = {version="1",features=["derive"]}
serde_json = "1"
schemars = "1"
[dev-dependencies]
tempfile = "3"
`);
writeFileSync(join(dir,"src","lib.rs"),'#[path="../../../src-tauri/src/settings.rs"]\nmod settings;\n');
copyFileSync(join(root,"Cargo.lock"),join(dir,"Cargo.lock"));
const result=spawnSync("cargo",["test","--manifest-path",join(dir,"Cargo.toml"),"--offline","--target-dir",join(root,"target"),"-j","1","--config","profile.dev.opt-level=0","--config","profile.dev.debug=0"],{cwd:root,stdio:"inherit"});
if(result.error)throw result.error;
process.exitCode=result.status??1;
