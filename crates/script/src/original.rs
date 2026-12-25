//! The profile for a game's own scripts, beside the strict profile for engine-native scripts.
//!
//! Original scripts expect the API their engine exposed, so the game registers those functions
//! as natives. Each source of scripts (the game's own files, its patches, each mod) runs in its
//! own environment holding only the natives the game granted that source. Everything else a
//! source reads or writes goes to one shared global namespace, as in the original engine: game
//! files define globals other files and mods use. The shared namespace holds the standard
//! library and never a native, so code compiled with `load` sees no natives.
//!
//! Capabilities bound direct access. A function keeps the environment of the source that defined
//! it, so a mod calling a game function runs game code with the game's natives, and a source may
//! pass a native it holds to others. Sources share one namespace and can replace each other's
//! functions, as they could in the original engine.
//!
//! The instruction budget covers coroutines too: see [`ScriptConfig::instruction_budget`].

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use lua_resume::capture::{Debug, Permanents};
use lua_resume_debug::new_lua_with_private_debug;
use mlua::{ChunkMode, FromLuaMulti, Function, IntoLuaMulti, Lua, StdLib, Table, Value};

use crate::config::ScriptConfig;
use crate::coroutines::Budget;
use crate::division::{DIVIDE_HOOK, DIVIDE_PERMANENT};
use crate::error::ScriptError;
use crate::host::DEFAULT_MEMORY_LIMIT;
use crate::load::{Loader, SharedLoader};
use crate::patches::Overlay;
use crate::sandbox::{lua_value_to_json, restrict_base};

/// One Lua state running a game's original scripts.
pub struct GameScripts {
    lua: Lua,
    config: ScriptConfig,
    instructions: Arc<AtomicU64>,
    natives: BTreeMap<String, Function>,
    sources: BTreeMap<String, Table>,
    /// Every source's environment and the namespace views in it, by name, for saving threads.
    environments: Vec<(String, Table)>,
    scheduler: crate::threads::Shared,
    /// Marks a scheduler sleep among a thread's yields; scripts cannot obtain it.
    sleep_token: Table,
    budget: Budget,
    /// The debug library for saving threads. It stays here and is never a global.
    debug: Debug,
    loader: SharedLoader,
    /// The standard values, named as they were before any script ran.
    standard: Permanents,
}

impl GameScripts {
    /// The standard library adds `coroutine` to the strict profile's `string`, `table`, `math`
    /// and `utf8`, since original scripts commonly use it.
    pub fn new(config: ScriptConfig) -> Result<Self, ScriptError> {
        let (lua, debug_table) = new_lua_with_private_debug(
            StdLib::STRING | StdLib::TABLE | StdLib::MATH | StdLib::UTF8 | StdLib::COROUTINE,
            mlua::LuaOptions::default(),
        )?;
        lua.set_memory_limit(DEFAULT_MEMORY_LIMIT)?;
        restrict_base(&lua)?;
        let instructions = Arc::new(AtomicU64::new(0));
        let budget = Budget::new(
            config.instruction_budget,
            config.resume_budget.as_ref(),
            Arc::clone(&instructions),
        );
        budget.hook_main(&lua);
        crate::coroutines::install(&lua, &budget)?;
        let loader = Loader::shared()?;
        crate::load::install(&lua, &loader)?;
        let mut standard = Permanents::standard(&lua)?;
        // `ipairs` loops hold this function between iterations, and Lua gives it no name.
        let (iterator, _, _): (Value, Value, Value) = lua.load("return ipairs({})").eval()?;
        standard
            .insert("ipairs iterator", iterator)
            .map_err(|error| refused(error.to_string()))?;
        // Scripts see the division function as the global `__lr_div`; it holds no capability.
        let divide = crate::division::create(&lua)?;
        lua.globals().raw_set(DIVIDE_HOOK, divide.clone())?;
        standard
            .insert(DIVIDE_PERMANENT, Value::Function(divide))
            .map_err(|error| refused(error.to_string()))?;
        let debug = Debug::new(&debug_table)?;
        let sleep_token = lua.create_table()?;
        Ok(Self {
            lua,
            config,
            instructions,
            natives: BTreeMap::new(),
            sources: BTreeMap::new(),
            environments: Vec::new(),
            scheduler: crate::threads::Shared::default(),
            sleep_token,
            budget,
            debug,
            loader,
            standard,
        })
    }

    /// Registers a native under a path such as `GetMapName` or `terrain.GetHeight`. Natives
    /// are registered before any source is added, so every source's grants are known up front.
    pub fn register_native<A, R, F>(&mut self, path: &str, native: F) -> Result<(), ScriptError>
    where
        A: FromLuaMulti,
        R: IntoLuaMulti,
        F: Fn(&Lua, A) -> mlua::Result<R> + Send + 'static,
    {
        let function = self.lua.create_function(native)?;
        self.register_function(path, function)
    }

    pub(crate) fn register_function(
        &mut self,
        path: &str,
        function: Function,
    ) -> Result<(), ScriptError> {
        self.check_native_registration(path)?;
        self.natives.insert(path.into(), function);
        Ok(())
    }

    pub(crate) fn check_native_registration(&self, path: &str) -> Result<(), ScriptError> {
        if !self.sources.is_empty() {
            return Err(refused(format!(
                "native {path} registered after sources were added"
            )));
        }
        segments(path)?;
        if self.natives.contains_key(path) {
            return Err(refused(format!("native {path} is registered twice")));
        }
        let nested = self.natives.keys().find(|other| {
            other.starts_with(&format!("{path}.")) || path.starts_with(&format!("{other}."))
        });
        if let Some(other) = nested {
            return Err(refused(format!(
                "native {path} nests with native {other}; a path is a function or a namespace"
            )));
        }
        Ok(())
    }

    /// Adds a source of scripts that may call exactly the natives in `grants`.
    pub fn add_source(&mut self, name: &str, grants: &[&str]) -> Result<(), ScriptError> {
        if self.sources.contains_key(name) {
            return Err(refused(format!("source {name} is added twice")));
        }
        // The natives at each namespace level, by path; the root is the source's environment.
        let mut levels = BTreeMap::from([(Vec::new(), self.lua.create_table()?)]);
        for &grant in grants {
            let native = self.natives.get(grant).ok_or_else(|| {
                refused(format!("source {name} is granted unknown native {grant}"))
            })?;
            grant_native(&self.lua, &mut levels, &segments(grant)?, native)?;
        }
        let env = root_environment(&self.lua, &levels[&Vec::new()])?;
        for path in levels.keys().filter(|path| !path.is_empty()) {
            let Some((last, parent)) = path.split_last() else {
                return Err(refused(format!(
                    "source {name} has an empty namespace path"
                )));
            };
            if let Value::Table(view) = levels[parent].raw_get::<Value>(last.as_str())? {
                self.environments
                    .push((format!("source {name} view {}", path.join(".")), view));
            }
        }
        self.environments
            .push((format!("source {name}"), env.clone()));
        self.sources.insert(name.into(), env);
        Ok(())
    }

    /// Runs one script file as `source`. Only source text is accepted.
    pub fn run(&mut self, source: &str, file: &str, text: &[u8]) -> Result<(), ScriptError> {
        let env = self.environment(source)?;
        self.instructions.store(0, Ordering::Relaxed);
        let prepared = self.prepare(text, file)?;
        let chunk = self
            .lua
            .load(prepared)
            .set_name(file)
            .set_mode(ChunkMode::Text)
            .set_environment(env);
        chunk.exec().map_err(|error| self.error(file, error))
    }

    /// Runs one of the game's original files as `source` after applying its patches, and
    /// returns the applied patch names.
    pub fn run_patched(
        &mut self,
        source: &str,
        file: &str,
        original: &[u8],
        overlay: &Overlay,
    ) -> Result<Vec<String>, ScriptError> {
        let patched = overlay.apply(file, original)?;
        self.run(source, file, &patched.source)?;
        Ok(patched.applied)
    }

    /// Calls the function at `path` in the shared namespace, as the engine calls a game's
    /// entry points. The function runs with the environment of the source that defined it.
    pub fn call<R: FromLuaMulti>(
        &mut self,
        path: &str,
        args: impl IntoLuaMulti,
    ) -> Result<R, ScriptError> {
        let function = match lookup(&self.lua, &segments(path)?)? {
            Value::Function(function) => function,
            other => {
                return Err(refused(format!(
                    "{path} is not a function (found {})",
                    other.type_name()
                )));
            }
        };
        self.instructions.store(0, Ordering::Relaxed);
        function.call(args).map_err(|error| self.error(path, error))
    }

    /// Evaluates `code` as `source` and returns its first result as JSON, for tools and tests.
    pub fn eval_json(
        &mut self,
        source: &str,
        code: &str,
    ) -> Result<serde_json::Value, ScriptError> {
        let env = self.environment(source)?;
        self.instructions.store(0, Ordering::Relaxed);
        let hooked = crate::error::lock(&self.loader, "loader")?.hooked(code)?;
        let chunk = self
            .lua
            .load(hooked)
            .set_name("<eval>")
            .set_mode(ChunkMode::Text)
            .set_environment(env);
        let value: Value = chunk.eval().map_err(|error| self.error("<eval>", error))?;
        Ok(lua_value_to_json(&value))
    }

    /// Caps the memory the Lua state may hold, in bytes.
    pub fn set_memory_limit(&mut self, bytes: usize) -> Result<(), ScriptError> {
        if bytes == 0 {
            return Err(refused("a memory limit must be positive".into()));
        }
        self.lua.set_memory_limit(bytes)?;
        Ok(())
    }

    /// The text to load for a chunk, in the form that lets threads running it be saved.
    pub(crate) fn prepare(&self, text: &[u8], name: &str) -> Result<String, ScriptError> {
        crate::error::lock(&self.loader, "loader")?.prepare(&self.lua, text, name)
    }

    pub(crate) fn loader(&self) -> &SharedLoader {
        &self.loader
    }

    /// The private debug capability for saving and restoring threads, built from the debug
    /// table that was never a global. Host-only: scripts cannot reach it.
    pub fn debug(&self) -> &Debug {
        &self.debug
    }

    pub(crate) fn environments(&self) -> &[(String, Table)] {
        &self.environments
    }

    pub(crate) fn standard(&self) -> &Permanents {
        &self.standard
    }

    /// The Lua state the scripts run in, for a host that restores or adopts values into it.
    /// Host-only: it grants a script nothing, because scripts see only their source's
    /// environment, and a host that sets globals or calls functions through it bypasses the
    /// instruction budget and the sandbox.
    pub fn lua(&self) -> &Lua {
        &self.lua
    }

    pub(crate) fn scheduler(&self) -> &crate::threads::Shared {
        &self.scheduler
    }

    pub(crate) fn sleep_token(&self) -> &Table {
        &self.sleep_token
    }

    pub(crate) fn instructions(&self) -> &Arc<AtomicU64> {
        &self.instructions
    }

    pub(crate) fn budget(&self) -> &Budget {
        &self.budget
    }

    pub(crate) fn natives(&self) -> &BTreeMap<String, Function> {
        &self.natives
    }

    fn environment(&self, source: &str) -> Result<Table, ScriptError> {
        self.sources
            .get(source)
            .cloned()
            .ok_or_else(|| refused(format!("unknown source {source}")))
    }

    fn error(&self, chunk: &str, error: mlua::Error) -> ScriptError {
        if error.to_string().contains("instruction budget") {
            ScriptError::BudgetExceeded {
                chunk: chunk.into(),
                budget: self.config.instruction_budget,
            }
        } else {
            ScriptError::from(error)
        }
    }
}

/// The identifiers of a dotted path, each a Lua name.
pub(crate) fn segments(path: &str) -> Result<Vec<String>, ScriptError> {
    let names: Vec<String> = path.split('.').map(str::to_owned).collect();
    let valid = names.iter().all(|name| {
        let mut bytes = name.bytes();
        bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
    });
    if valid {
        Ok(names)
    } else {
        Err(refused(format!("{path:?} is not a dotted Lua name")))
    }
}

/// Records `native` at `path`, creating a namespace view for each level above it.
fn grant_native(
    lua: &Lua,
    levels: &mut BTreeMap<Vec<String>, Table>,
    path: &[String],
    native: &Function,
) -> Result<(), ScriptError> {
    for depth in 1..path.len() {
        let prefix = path[..depth].to_vec();
        if !levels.contains_key(&prefix) {
            let natives = lua.create_table()?;
            let view = forwarding(lua, prefix.clone(), natives.clone())?;
            levels[&path[..depth - 1]].raw_set(path[depth - 1].as_str(), view)?;
            levels.insert(prefix, natives);
        }
    }
    let Some((last, parent)) = path.split_last() else {
        return Err(refused(format!("native path {path:?} is empty")));
    };
    levels[parent].raw_set(last.as_str(), native.clone())?;
    Ok(())
}

/// A source's environment: a view of the whole shared namespace that holds no keys itself.
/// Reads find a granted native first, then the global; writes go to the globals. The globals
/// table is never rebound, so the view resolves through tables (`natives` falls back to the
/// globals) where a nested view runs a function: a game reads globals constantly, and a table
/// lookup costs a fraction of a host call. The globals' own metamethods still apply, so a game
/// that guards undeclared globals keeps its guard.
fn root_environment(lua: &Lua, natives: &Table) -> Result<Table, ScriptError> {
    let globals = lua.globals();
    let fallback = lua.create_table()?;
    fallback.raw_set("__index", globals.clone())?;
    natives.set_metatable(Some(fallback));
    let meta = lua.create_table()?;
    meta.raw_set("__index", natives.clone())?;
    meta.raw_set("__newindex", globals)?;
    let env = lua.create_table()?;
    env.set_metatable(Some(meta));
    Ok(env)
}

/// A view of the shared namespace at `path` that holds no keys itself. Reads find a granted
/// native in `natives` first, then the shared value; writes always go to the shared namespace.
/// Natives therefore stay visible however the game rebinds or extends the namespace, and the
/// game's own entries show through.
fn forwarding(lua: &Lua, path: Vec<String>, natives: Table) -> Result<Table, ScriptError> {
    let meta = lua.create_table()?;
    let read = path.clone();
    meta.raw_set(
        "__index",
        lua.create_function(move |lua, (_, key): (Table, Value)| {
            let native: Value = natives.raw_get(key.clone())?;
            if !native.is_nil() {
                return Ok(native);
            }
            match lookup(lua, &read)? {
                Value::Table(shared) => shared.get::<Value>(key),
                _ => Ok(Value::Nil),
            }
        })?,
    )?;
    meta.raw_set(
        "__newindex",
        lua.create_function(move |lua, (_, key, value): (Table, Value, Value)| {
            match lookup(lua, &path)? {
                Value::Table(shared) => shared.set(key, value),
                _ => Err(mlua::Error::RuntimeError(format!(
                    "cannot assign into {}: it is not a table",
                    path.join(".")
                ))),
            }
        })?,
    )?;
    let table = lua.create_table()?;
    table.set_metatable(Some(meta));
    Ok(table)
}

/// The value at `path` in the shared namespace, or nil where the path stops.
pub(crate) fn lookup(lua: &Lua, path: &[String]) -> mlua::Result<Value> {
    let mut value = Value::Table(lua.globals());
    for name in path {
        value = match value {
            Value::Table(table) => table.get(name.as_str())?,
            _ => return Ok(Value::Nil),
        };
    }
    Ok(value)
}

fn refused(message: String) -> ScriptError {
    ScriptError::Sandbox { message }
}

#[cfg(test)]
mod tests {
    use mlua::{Table, Value};

    use super::{GameScripts, ScriptConfig};

    /// The source environment resolves a global through tables, granted natives first, so a read
    /// runs no host function.
    #[test]
    fn a_source_environment_reads_through_tables() {
        let mut scripts = GameScripts::new(ScriptConfig::default()).unwrap();
        scripts
            .register_native("GetMapName", |_, ()| Ok("Crater"))
            .unwrap();
        scripts.add_source("game", &["GetMapName"]).unwrap();
        let env = scripts.environment("game").unwrap();
        let meta = env.metatable().unwrap();
        let Value::Table(natives) = meta.raw_get::<Value>("__index").unwrap() else {
            panic!("the environment reads through a function");
        };
        assert!(matches!(
            natives.raw_get::<Value>("GetMapName").unwrap(),
            Value::Function(_)
        ));
        let fallback: Table = natives.metatable().unwrap().raw_get("__index").unwrap();
        assert_eq!(fallback, scripts.lua().globals());
        assert_eq!(
            meta.raw_get::<Table>("__newindex").unwrap(),
            scripts.lua().globals()
        );
    }
}
