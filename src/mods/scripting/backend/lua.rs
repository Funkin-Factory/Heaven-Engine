use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use mlua::{Function, Lua, LuaOptions, MultiValue, RegistryKey, StdLib, Table, Value};

use crate::mods::{ModRegistry, ScriptScope};
use crate::scripting::api::ScriptContext;
use crate::scripting::events::{HookKind, ScriptEvent};
use crate::scripting::value::{ScriptLanguage, ScriptValue};
use crate::utils::constants::SCRIPT_EXT_LUA;

use super::api::collect_api_entries;
use super::context::with_tls_context;
use super::lua_api::{LuaEvent, build_base_env, script_value_from_lua, script_value_into_lua};
use super::lua_budget;
use super::lua_resolver::LuaModuleResolver;
use super::rhai_resolver::vfs_rel_for_script;
use super::traits::{ScriptBackend, ScriptError, ScriptInstance, ScriptLoc, ScriptSource};

const BASE_ENV_REGISTRY_KEY: &str = "__heaven_lua_base_env";
const MODULE_CACHE_REGISTRY_KEY: &str = "__heaven_lua_module_cache";

fn init_lua_vm() -> Result<Arc<Lua>, String> {
    let libs = StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::BIT;
    let lua = Lua::new_with(libs, LuaOptions::default())
        .map_err(|err| format!("failed to initialize LuaJIT VM: {err}"))?;
    lua_budget::install(&lua)
        .map_err(|err| format!("failed to install the Lua watchdog: {err}"))?;
    let base_env = build_base_env(&lua, &collect_api_entries())
        .map_err(|err| format!("failed to build Lua API environment: {err}"))?;
    lua.set_named_registry_value(BASE_ENV_REGISTRY_KEY, base_env)
        .map_err(|err| format!("failed to register Lua base environment: {err}"))?;
    let module_cache = lua
        .create_table()
        .map_err(|err| format!("failed to allocate Lua module cache: {err}"))?;
    lua.set_named_registry_value(MODULE_CACHE_REGISTRY_KEY, module_cache)
        .map_err(|err| format!("failed to register Lua module cache: {err}"))?;
    Ok(Arc::new(lua))
}

fn clear_lua_module_cache(lua: &Lua) {
    if let Ok(fresh) = lua.create_table() {
        let _ = lua.set_named_registry_value(MODULE_CACHE_REGISTRY_KEY, fresh);
    }
}

/// LuaJIT scripting backend backed by `mlua`.
/// The underlying Lua VM is lazily initialized on the first `.lua` script compilation and
/// released on `invalidate_caches()` once no Lua script instances remain alive, keeping
/// memory usage at 0 bytes when Lua is unused.
pub struct LuaBackend {
    vm: Mutex<Option<Arc<Lua>>>,
    registry: Option<ModRegistry>,
    resolver: Option<Arc<LuaModuleResolver>>,
}

impl Default for LuaBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl LuaBackend {
    pub fn new() -> Self {
        Self {
            vm: Mutex::new(None),
            registry: None,
            resolver: None,
        }
    }

    pub fn with_registry(registry: ModRegistry) -> Self {
        let resolver = Arc::new(LuaModuleResolver::new(registry.clone()));
        Self {
            vm: Mutex::new(None),
            registry: Some(registry),
            resolver: Some(resolver),
        }
    }

    fn get_or_init_vm(&self) -> Result<Arc<Lua>, String> {
        let mut guard = self
            .vm
            .lock()
            .map_err(|_| "LuaBackend VM mutex poisoned".to_string())?;
        if let Some(lua) = guard.as_ref() {
            return Ok(Arc::clone(lua));
        }
        let lua = init_lua_vm()?;
        *guard = Some(Arc::clone(&lua));
        Ok(lua)
    }
}

impl ScriptBackend for LuaBackend {
    fn language(&self) -> ScriptLanguage {
        ScriptLanguage::Lua
    }

    fn extensions(&self) -> &[&str] {
        &[SCRIPT_EXT_LUA]
    }

    fn watched_module_paths(&self) -> Vec<PathBuf> {
        self.resolver
            .as_ref()
            .map(|r| r.watched_paths())
            .unwrap_or_default()
    }

    fn invalidate_caches(&self) {
        if let Some(res) = &self.resolver {
            res.clear_caches();
        }
        if let Some(reg) = &self.registry {
            reg.clear_script_io_memo();
        }
        let released_vm = {
            let Ok(mut guard) = self.vm.lock() else {
                return;
            };
            if let Some(lua) = guard.as_ref() {
                clear_lua_module_cache(lua);
                let _ = lua.gc_collect();
                let _ = lua.gc_collect();
                // When no LuaScriptInstance holds a reference to the VM, take and drop the idle
                // VM outside the mutex so Lua GC RAM returns to 0 and hides in the debug overlay.
                if Arc::strong_count(lua) == 1 {
                    guard.take()
                } else {
                    None
                }
            } else {
                None
            }
        };
        drop(released_vm);
    }

    fn gc_memory_bytes(&self) -> Option<usize> {
        let guard = self.vm.lock().ok()?;
        let lua = guard.as_ref()?;
        Some(lua.used_memory())
    }

    fn compile(&self, source: ScriptSource) -> Result<Box<dyn ScriptInstance>, ScriptError> {
        let vfs_rel =
            vfs_rel_for_script(self.registry.as_ref(), source.path.as_deref(), &source.id);
        let file = display_script_file(&source.mod_id, &vfs_rel, source.path.is_some());

        let lua = self
            .get_or_init_vm()
            .map_err(|message| ScriptError::Compile {
                script_id: source.id.clone(),
                loc: ScriptLoc {
                    file: file.clone(),
                    line: None,
                    column: None,
                },
                message,
            })?;

        let env = create_script_env(&lua, self.resolver.clone(), Some(vfs_rel.clone()))
            .map_err(|err| compile_failure(&source.id, &file, &err))?;

        let chunk_name = format!("@{file}");
        let main_fn = lua
            .load(&source.code)
            .set_name(&chunk_name)
            .set_environment(env.clone())
            .into_function()
            .map_err(|err| compile_failure(&source.id, &file, &err))?;

        let env_key = lua
            .create_registry_value(env)
            .map_err(|err| compile_failure(&source.id, &file, &err))?;
        let chunk_key = lua
            .create_registry_value(main_fn)
            .map_err(|err| compile_failure(&source.id, &file, &err))?;

        Ok(Box::new(LuaScriptInstance {
            lua,
            id: source.id,
            mod_id: source.mod_id,
            scope_filter: source.scope,
            priority: source.priority,
            path: source.path,
            file_label: file,
            env_key: Some(env_key),
            chunk_key: Some(chunk_key),
            mentioned_names: scan_mentioned_lua_names(&source.code),
            initialized: false,
        }))
    }
}

fn create_script_env(
    lua: &Lua,
    resolver: Option<Arc<LuaModuleResolver>>,
    source_vfs_rel: Option<String>,
) -> mlua::Result<Table> {
    let base_env: Table = lua.named_registry_value(BASE_ENV_REGISTRY_KEY)?;

    let env = lua.create_table()?;
    let meta = lua.create_table()?;
    meta.raw_set("__index", base_env)?;
    env.set_metatable(Some(meta))?;

    let this_state = lua.create_table()?;
    env.raw_set("this", this_state)?;
    env.raw_set("_G", env.clone())?;

    let require_fn = lua.create_function(move |lua, mod_name: String| {
        let Some(res) = &resolver else {
            return Err(mlua::Error::runtime(format!(
                "Lua module '{mod_name}' cannot be resolved without a ModRegistry"
            )));
        };
        let (disk_path, vfs_rel, code) = res
            .resolve_module(source_vfs_rel.as_deref(), &mod_name)
            .map_err(mlua::Error::runtime)?;

        let cache_key = disk_path.to_string_lossy().into_owned();
        let cache: Table = lua.named_registry_value(MODULE_CACHE_REGISTRY_KEY)?;
        let cached: Value = cache.raw_get(cache_key.as_str())?;
        if !matches!(cached, Value::Nil) {
            return Ok(cached);
        }

        let _loading_guard = res
            .begin_loading(&disk_path)
            .map_err(mlua::Error::runtime)?;
        let mod_env = create_script_env(lua, Some(Arc::clone(res)), Some(vfs_rel.clone()))?;
        let chunk = lua
            .load(&code)
            .set_name(format!("@{vfs_rel}"))
            .set_environment(mod_env);
        let result: Value = chunk.eval()?;
        let stored = if matches!(result, Value::Nil) {
            Value::Boolean(true)
        } else {
            result
        };
        cache.raw_set(cache_key, stored.clone())?;
        Ok(stored)
    })?;
    env.raw_set("require", require_fn)?;

    Ok(env)
}

fn display_script_file(mod_id: &str, rel: &str, had_path: bool) -> String {
    let rooted = rel.starts_with('/') || rel.contains(':');
    if had_path && !mod_id.is_empty() && !rooted {
        format!("{mod_id}/{rel}")
    } else {
        rel.to_string()
    }
}

/// Names that appear in `code` outside comments, as an identifier or as a whole string
/// (`_G["on_beat"]`). A script can define a hook in many ways (`function on_beat()`,
/// `on_beat = other`), so before it runs any mention counts as a possible hook; a script that
/// never names one is not run for it.
fn scan_mentioned_lua_names(code: &str) -> HashSet<String> {
    let is_name_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || !b.is_ascii();
    let bytes = code.as_bytes();
    let mut names = HashSet::new();
    let mut add = |text: Option<&str>| {
        if let Some(name) = text.filter(|t| !t.is_empty() && t.bytes().all(is_name_byte))
            && !names.contains(name)
        {
            names.insert(name.to_string());
        }
    };
    let mut pos = 0;
    while let Some(&byte) = bytes.get(pos) {
        let start = pos;
        match byte {
            b'-' if bytes.get(pos + 1) == Some(&b'-') => {
                pos = match lua_long_bracket(code, start + 2) {
                    Some((_, end)) => end,
                    None => bytes[start..]
                        .iter()
                        .position(|&b| b == b'\n')
                        .map_or(bytes.len(), |len| start + len),
                };
            }
            b'"' | b'\'' => {
                pos += 1;
                while let Some(&b) = bytes.get(pos)
                    && b != byte
                {
                    pos += if b == b'\\' { 2 } else { 1 };
                }
                add(code.get(start + 1..pos));
                pos += 1;
            }
            b'[' => match lua_long_bracket(code, start) {
                Some((text, end)) => {
                    add(Some(text));
                    pos = end;
                }
                None => pos += 1,
            },
            _ if is_name_byte(byte) => {
                while bytes.get(pos).is_some_and(|&b| is_name_byte(b)) {
                    pos += 1;
                }
                add(code.get(start..pos));
            }
            _ => pos += 1,
        }
    }
    names
}

/// The text of the long bracket (`[[…]]`, `[=[…]=]`) that opens at `start`, and where it ends.
fn lua_long_bracket(code: &str, start: usize) -> Option<(&str, usize)> {
    let rest = code.get(start..)?.strip_prefix('[')?;
    let level = rest.bytes().take_while(|&b| b == b'=').count();
    let body = rest.get(level..)?.strip_prefix('[')?;
    let close = format!("]{}]", "=".repeat(level));
    let (text, _) = body.split_once(close.as_str())?;
    Some((text, start + level + 2 + text.len() + close.len()))
}

fn parse_lua_error(err: &mlua::Error, default_file: &str) -> (ScriptLoc, String) {
    let raw = err.to_string();
    let first_line = raw.lines().next().unwrap_or(&raw).trim();
    // Strip common mlua prefixes like "syntax error: " or "runtime error: ".
    let stripped = first_line
        .strip_prefix("syntax error: ")
        .or_else(|| first_line.strip_prefix("runtime error: "))
        .unwrap_or(first_line);

    if let Some((file, line, msg)) = extract_lua_file_line(stripped) {
        let mut full_msg = msg.to_string();
        if let Some(rest_idx) = raw.find('\n') {
            let tail = raw[rest_idx..].trim_end();
            if !tail.is_empty() {
                full_msg.push_str(tail);
            }
        }
        return (
            ScriptLoc {
                file: if file.is_empty() {
                    default_file.to_string()
                } else {
                    file
                },
                line: Some(line),
                column: None,
            },
            full_msg,
        );
    }

    (
        ScriptLoc {
            file: default_file.to_string(),
            line: None,
            column: None,
        },
        stripped.to_string(),
    )
}

fn extract_lua_file_line(line: &str) -> Option<(String, u32, &str)> {
    // Pattern 1: `[string "@path/file.lua"]:12: message` or `[string "name"]:12: message`
    if let Some(rest) = line.strip_prefix("[string \"")
        && let Some((chunk_name, after_quote)) = rest.split_once("\"]:")
        && let Some((line_str, msg)) = after_quote.split_once(':')
        && let Ok(line_num) = line_str.trim().parse::<u32>()
    {
        let file = chunk_name
            .strip_prefix('@')
            .unwrap_or(chunk_name)
            .to_string();
        return Some((file, line_num, msg.trim()));
    }

    // Pattern 2: `path/file.lua:12: message` (when chunk name begins with `@`, Lua strips `@`
    // and emits `file:line: message` directly).
    let colon_positions = line.match_indices(':').map(|(i, _)| i);
    for first_colon in colon_positions {
        let after_first = &line[first_colon + 1..];
        if let Some((num_part, msg_part)) = after_first.split_once(':')
            && !num_part.is_empty()
            && num_part.bytes().all(|b| b.is_ascii_digit())
            && let Ok(line_num) = num_part.parse::<u32>()
        {
            let file = line[..first_colon]
                .trim()
                .strip_prefix('@')
                .unwrap_or(line[..first_colon].trim())
                .to_string();
            return Some((file, line_num, msg_part.trim()));
        }
    }
    None
}

fn compile_failure(script_id: &str, file: &str, err: &mlua::Error) -> ScriptError {
    let (loc, message) = parse_lua_error(err, file);
    ScriptError::Compile {
        script_id: script_id.to_string(),
        loc,
        message,
    }
}

fn runtime_failure(script_id: &str, file: &str, hook: &str, err: &mlua::Error) -> ScriptError {
    let (loc, message) = parse_lua_error(err, file);
    ScriptError::Runtime {
        script_id: script_id.to_string(),
        loc,
        hook: hook.to_string(),
        message,
    }
}

pub struct LuaScriptInstance {
    lua: Arc<Lua>,
    id: String,
    mod_id: String,
    scope_filter: ScriptScope,
    priority: i32,
    path: Option<PathBuf>,
    file_label: String,
    env_key: Option<RegistryKey>,
    chunk_key: Option<RegistryKey>,
    /// Names the source mentions, which stand for its functions until it runs; empty after.
    mentioned_names: HashSet<String>,
    initialized: bool,
}

impl Drop for LuaScriptInstance {
    fn drop(&mut self) {
        if let Some(key) = self.chunk_key.take() {
            let _ = self.lua.remove_registry_value(key);
        }
        if let Some(key) = self.env_key.take() {
            let _ = self.lua.remove_registry_value(key);
        }
    }
}

impl LuaScriptInstance {
    fn env_table(&self) -> mlua::Result<Table> {
        let key = self
            .env_key
            .as_ref()
            .ok_or_else(|| mlua::Error::runtime("Lua script environment has been dropped"))?;
        self.lua.registry_value(key)
    }

    /// The global function `name` of the script, as it is now: scripts can assign and remove
    /// their hooks while they run.
    fn global_fn(&self, name: &str) -> mlua::Result<Option<Function>> {
        // The engine's own `require` is not one of the script's functions.
        if name == "require" {
            return Ok(None);
        }
        match self.env_table()?.raw_get(name)? {
            Value::Function(func) => Ok(Some(func)),
            _ => Ok(None),
        }
    }

    /// Whether the script defines `name`. Before it runs, whether it could.
    fn may_define_fn(&self, name: &str) -> bool {
        if self.initialized {
            matches!(self.global_fn(name), Ok(Some(_)))
        } else {
            self.mentioned_names.contains(name)
        }
    }

    fn ensure_initialized(&mut self, ctx: &mut ScriptContext) -> Result<(), ScriptError> {
        if self.initialized {
            return Ok(());
        }
        self.initialized = true;
        self.mentioned_names = HashSet::new();
        ctx.current_script_id = self.id.clone();
        ctx.current_mod_id = self.mod_id.clone();

        let Some(chunk_key) = self.chunk_key.take() else {
            return Ok(());
        };
        let main_fn: Function = self
            .lua
            .registry_value(&chunk_key)
            .map_err(|err| runtime_failure(&self.id, &self.file_label, "top-level", &err))?;
        let _ = self.lua.remove_registry_value(chunk_key);

        let _budget = lua_budget::enter(&self.lua);
        let placeholder = ctx.empty_placeholder();
        let owned_ctx = std::mem::replace(ctx, placeholder);
        let (returned_ctx, res) = with_tls_context(owned_ctx, || main_fn.call::<()>(()));
        *ctx = returned_ctx;
        res.map_err(|err| runtime_failure(&self.id, &self.file_label, "top-level", &err))
    }
}

impl ScriptInstance for LuaScriptInstance {
    fn id(&self) -> &str {
        &self.id
    }

    fn mod_id(&self) -> &str {
        &self.mod_id
    }

    fn scope(&self) -> &ScriptScope {
        &self.scope_filter
    }

    fn priority(&self) -> i32 {
        self.priority
    }

    fn language(&self) -> &ScriptLanguage {
        &ScriptLanguage::Lua
    }

    fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn has_hook(&self, hook: &HookKind) -> bool {
        self.may_define_fn(hook.canonical_name())
    }

    fn call_hook(
        &mut self,
        hook: &HookKind,
        event: &mut ScriptEvent,
        ctx: &mut ScriptContext,
    ) -> Result<ScriptValue, ScriptError> {
        let fn_name = hook.canonical_name();
        if !self.initialized
            && !matches!(hook, HookKind::Create)
            && !self.mentioned_names.contains(fn_name)
        {
            return Ok(ScriptValue::Null);
        }
        self.ensure_initialized(ctx)?;
        let Some(func) = self
            .global_fn(fn_name)
            .map_err(|err| runtime_failure(&self.id, &self.file_label, fn_name, &err))?
        else {
            return Ok(ScriptValue::Null);
        };

        ctx.current_script_id = self.id.clone();
        ctx.current_mod_id = self.mod_id.clone();

        let shared_event = LuaEvent::from_event(event.clone());
        let ev_tbl = shared_event
            .to_lua_table(&self.lua)
            .map_err(|err| runtime_failure(&self.id, &self.file_label, fn_name, &err))?;

        let _budget = lua_budget::enter(&self.lua);
        let placeholder = ctx.empty_placeholder();
        let owned_ctx = std::mem::replace(ctx, placeholder);
        let (returned_ctx, call_res) = with_tls_context(owned_ctx, || func.call::<Value>(ev_tbl));
        *ctx = returned_ctx;
        shared_event.snapshot_into(event);

        match call_res {
            Ok(val) => Ok(script_value_from_lua(&val)),
            Err(err) => Err(runtime_failure(&self.id, &self.file_label, fn_name, &err)),
        }
    }

    fn call_fn(
        &mut self,
        fn_name: &str,
        args: &[ScriptValue],
        ctx: &mut ScriptContext,
    ) -> Result<ScriptValue, ScriptError> {
        if !self.initialized && !self.mentioned_names.contains(fn_name) {
            return Ok(ScriptValue::Null);
        }
        self.ensure_initialized(ctx)?;
        let Some(func) = self
            .global_fn(fn_name)
            .map_err(|err| runtime_failure(&self.id, &self.file_label, fn_name, &err))?
        else {
            return Ok(ScriptValue::Null);
        };

        ctx.current_script_id = self.id.clone();
        ctx.current_mod_id = self.mod_id.clone();

        let mut lua_args = MultiValue::with_capacity(args.len());
        for arg in args {
            let converted = script_value_into_lua(&self.lua, arg.clone())
                .map_err(|err| runtime_failure(&self.id, &self.file_label, fn_name, &err))?;
            lua_args.push_back(converted);
        }

        let _budget = lua_budget::enter(&self.lua);
        let placeholder = ctx.empty_placeholder();
        let owned_ctx = std::mem::replace(ctx, placeholder);
        let (returned_ctx, call_res) = with_tls_context(owned_ctx, || func.call::<Value>(lua_args));
        *ctx = returned_ctx;

        match call_res {
            Ok(val) => Ok(script_value_from_lua(&val)),
            Err(err) => Err(runtime_failure(&self.id, &self.file_label, fn_name, &err)),
        }
    }
}
