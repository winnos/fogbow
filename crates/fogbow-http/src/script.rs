use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use hyper::{HeaderMap, header::CONTENT_TYPE};
use rquickjs::{Context, Ctx, Error, Function, Object, Runtime, Value, function::Func};

use crate::{CollectedResponse, Variables, redact::SecretValues};

const DEADLINE: Duration = Duration::from_secs(1);
const HEAP: usize = 32 * 1024 * 1024;
const STACK: usize = 1024 * 1024;
const LOG: usize = 64 * 1024;
const TESTS: usize = 1_000;
const TEST_TEXT: usize = 1024;
const KEYS: usize = 256;
const VARIABLE_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestResult {
    pub name: String,
    pub passed: bool,
    pub message: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptErrorKind {
    Syntax,
    Thrown,
    Timeout,
    MemoryLimit,
    Limit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptError {
    pub kind: ScriptErrorKind,
    pub message: String,
}

#[derive(Clone, Debug, Default)]
pub struct HandlerOutcome {
    pub tests: Vec<TestResult>,
    pub log: String,
    pub globals_changed: bool,
    pub error: Option<ScriptError>,
}

pub fn run_pre_request(
    source: &str,
    globals: &mut Variables,
    variables: &mut Variables,
) -> HandlerOutcome {
    execute(source, globals, Some(variables), None, false).0
}

pub fn run_response_handler(
    source: &str,
    globals: &mut Variables,
    response: &CollectedResponse,
) -> HandlerOutcome {
    execute(source, globals, None, Some(response), false).0
}

#[derive(Default)]
struct State {
    globals: Variables,
    variables: Variables,
    tests: Vec<TestResult>,
    log: String,
    limit: Option<&'static str>,
    captured: Option<SecretValues>,
}

type Shared = Rc<RefCell<State>>;

pub(crate) fn execute(
    source: &str,
    globals: &mut Variables,
    variables: Option<&mut Variables>,
    response: Option<&CollectedResponse>,
    capture: bool,
) -> (HandlerOutcome, SecretValues) {
    let state = Rc::new(RefCell::new(State {
        globals: globals.clone(),
        variables: variables.as_deref().cloned().unwrap_or_default(),
        captured: capture.then(SecretValues::default),
        ..State::default()
    }));
    let evaluated = evaluate(source, state.clone(), response);
    let mut state = state.borrow_mut();
    let error = state
        .limit
        .filter(|_| !matches!(&evaluated, Err(error) if error.kind == ScriptErrorKind::Timeout))
        .map(|limit| error(ScriptErrorKind::Limit, limit))
        .or_else(|| evaluated.err());
    let globals_changed = *globals != state.globals;
    *globals = std::mem::take(&mut state.globals);
    if let Some(variables) = variables {
        *variables = std::mem::take(&mut state.variables);
    }
    let outcome = HandlerOutcome {
        tests: std::mem::take(&mut state.tests),
        log: std::mem::take(&mut state.log),
        globals_changed,
        error,
    };
    (outcome, state.captured.take().unwrap_or_default())
}

fn evaluate(
    source: &str,
    state: Shared,
    response: Option<&CollectedResponse>,
) -> Result<(), ScriptError> {
    let deadline = Instant::now() + DEADLINE;
    let runtime = Runtime::new().map_err(|error| js_error(None, error, ScriptErrorKind::Thrown))?;
    runtime.set_memory_limit(HEAP);
    runtime.set_max_stack_size(STACK);
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
    let unhandled = Rc::new(Cell::new(0usize));
    let tracked = unhandled.clone();
    runtime.set_host_promise_rejection_tracker(Some(Box::new(move |_, _, _, handled| {
        let count = tracked.get();
        tracked.set(if handled {
            count.saturating_sub(1)
        } else {
            count.saturating_add(1)
        });
    })));
    let context =
        Context::full(&runtime).map_err(|error| js_error(None, error, ScriptErrorKind::Thrown))?;
    let result = context.with(|ctx| {
        bind(&ctx, state, response)
            .map_err(|error| js_error(Some(&ctx), error, ScriptErrorKind::Thrown))?;
        let constructor: Function = ctx
            .globals()
            .get("Function")
            .map_err(|error| js_error(Some(&ctx), error, ScriptErrorKind::Thrown))?;
        let strict_source = format!("\"use strict\";\n{source}");
        let function: Function = constructor
            .call((strict_source,))
            .map_err(|error| js_error(Some(&ctx), error, ScriptErrorKind::Syntax))?;
        function
            .call::<_, ()>(())
            .map_err(|error| js_error(Some(&ctx), error, ScriptErrorKind::Thrown))
    });
    check_time(deadline)?;
    result?;
    loop {
        check_time(deadline)?;
        match runtime.execute_pending_job() {
            Ok(true) => {}
            Ok(false) => break,
            Err(job) => {
                let error = job
                    .0
                    .with(|ctx| js_error(Some(&ctx), Error::Exception, ScriptErrorKind::Thrown));
                check_time(deadline)?;
                return Err(error);
            }
        }
    }
    if unhandled.get() != 0 {
        return Err(error(
            ScriptErrorKind::Thrown,
            "unhandled promise rejection",
        ));
    }
    Ok(())
}

fn check_time(deadline: Instant) -> Result<(), ScriptError> {
    if Instant::now() >= deadline {
        return Err(error(
            ScriptErrorKind::Timeout,
            "handler exceeded one second",
        ));
    }
    Ok(())
}

fn error(kind: ScriptErrorKind, message: &str) -> ScriptError {
    ScriptError {
        kind,
        message: limited(message, TEST_TEXT).to_owned(),
    }
}

fn js_error(ctx: Option<&Ctx<'_>>, cause: Error, fallback: ScriptErrorKind) -> ScriptError {
    let message = if cause.is_exception() {
        let caught = ctx.expect("JS exception needs a context").catch();
        if let Some(text) = caught.as_string() {
            text.to_string().ok()
        } else {
            caught
                .into_exception()
                .and_then(|exception| exception.message())
        }
    } else {
        None
    }
    .unwrap_or_else(|| cause.to_string());
    let kind = if matches!(cause, Error::Allocation) || message.contains("out of memory") {
        ScriptErrorKind::MemoryLimit
    } else {
        fallback
    };
    error(kind, &message)
}

fn bind<'js>(
    ctx: &Ctx<'js>,
    state: Shared,
    response: Option<&CollectedResponse>,
) -> rquickjs::Result<()> {
    ctx.globals().remove("Atomics")?;
    ctx.globals().remove("SharedArrayBuffer")?;
    let client = Object::new(ctx.clone())?;
    client.set("global", variable_binding(ctx, state.clone(), false)?)?;
    let log = state.clone();
    client.set(
        "log",
        Func::from(move |message: String| {
            let mut state = log.borrow_mut();
            if !state.log.is_empty() && state.log.len() < LOG {
                state.log.push('\n');
            }
            let remaining = LOG - state.log.len();
            state.log.push_str(limited(&message, remaining));
        }),
    )?;
    ctx.globals().set("client", client)?;
    // Bind wrappers inside the fresh context. Native functions are captured only
    // by the wrappers and can only copy strings, record a test, or append a log.
    let wrap_log: Function = ctx.eval("(client => { const log = client.log, text = String; client.log = (...values) => log(values.map(text).join(' ')); })")?;
    wrap_log.call::<_, ()>((ctx.globals().get::<_, Object>("client")?,))?;
    if let Some(response) = response {
        bind_response(ctx, state, response)
    } else {
        let request = Object::new(ctx.clone())?;
        request.set("variables", variable_binding(ctx, state, true)?)?;
        ctx.globals().set("request", request)
    }
}

fn variable_binding<'js>(
    ctx: &Ctx<'js>,
    state: Shared,
    request: bool,
) -> rquickjs::Result<Object<'js>> {
    let object = Object::new(ctx.clone())?;
    let setter = state.clone();
    object.set(
        "set",
        Func::from(move |name: String, value: String| {
            let mut state = setter.borrow_mut();
            let vars = variables(&mut state, request);
            let old = vars.get(&name);
            let keys = vars.len() + usize::from(old.is_none());
            let bytes = vars
                .iter()
                .map(|(key, value)| key.len() + value.len())
                .sum::<usize>()
                + name.len()
                + value.len()
                - old.map_or(0, |old| name.len() + old.len());
            if keys > KEYS || bytes > VARIABLE_BYTES {
                state.limit = Some(if request {
                    "request variable limit exceeded"
                } else {
                    "client.global limit exceeded"
                });
                return false;
            }
            if let Some(captured) = &mut state.captured {
                captured.insert(&name, &value);
            }
            variables(&mut state, request).insert(name, value);
            true
        }),
    )?;
    let getter = state.clone();
    object.set(
        "get",
        Func::from(move |name: String| {
            variables(&mut getter.borrow_mut(), request)
                .get(&name)
                .cloned()
        }),
    )?;
    if !request {
        let empty = state.clone();
        object.set(
            "isEmpty",
            Func::from(move || empty.borrow().globals.is_empty()),
        )?;
        let clear = state.clone();
        object.set(
            "clear",
            Func::from(move |name: String| {
                clear.borrow_mut().globals.remove(&name);
            }),
        )?;
        object.set(
            "clearAll",
            Func::from(move || state.borrow_mut().globals.clear()),
        )?;
    }
    let wrap: Function = ctx.eval("(vars => { const set = vars.set, text = String; vars.set = (k, v) => { if (!set(text(k), text(v))) throw new RangeError('variable limit exceeded'); }; return vars; })")?;
    wrap.call((object,))
}

fn variables(state: &mut State, request: bool) -> &mut Variables {
    if request {
        &mut state.variables
    } else {
        &mut state.globals
    }
}

fn bind_response(
    ctx: &Ctx<'_>,
    state: Shared,
    response: &CollectedResponse,
) -> rquickjs::Result<()> {
    let content_type = response
        .head
        .headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(content_type);
    let encoding = content_type
        .as_ref()
        .and_then(|(_, charset)| *charset)
        .and_then(|charset| encoding_rs::Encoding::for_label(charset.as_bytes()));
    let body = match encoding {
        Some(encoding) => encoding.decode(&response.body).0,
        None => String::from_utf8_lossy(&response.body),
    };
    let apply_json = content_type
        .as_ref()
        .is_some_and(|(mime, _)| mime == "application/json" || mime.ends_with("+json"));
    let value = if apply_json {
        match ctx.json_parse(body.as_bytes()) {
            Ok(value) => value,
            Err(Error::Exception) => {
                let cause = js_error(Some(ctx), Error::Exception, ScriptErrorKind::Syntax);
                if cause.kind == ScriptErrorKind::MemoryLimit {
                    return Err(Error::Allocation);
                }
                rquickjs::String::from_str(ctx.clone(), &body)?.into_value()
            }
            Err(error) => return Err(error),
        }
    } else {
        rquickjs::String::from_str(ctx.clone(), &body)?.into_value()
    };
    let object = Object::new(ctx.clone())?;
    let headers = Object::new(ctx.clone())?;
    let values = Rc::new(response.head.headers.clone());
    headers.set(
        "valuesOf",
        Func::from(move |name: String| header_values(&values, &name).collect::<Vec<_>>()),
    )?;
    let install_headers: Function = ctx.eval("(headers => { const values = headers.valuesOf; headers.valueOf = name => values(name)[0] ?? null; })")?;
    install_headers.call::<_, ()>((headers.clone(),))?;
    object.set("status", response.head.status.as_u16())?;
    let content = if let Some((mime, charset)) = content_type {
        let content = Object::new(ctx.clone())?;
        content.set("mimeType", mime)?;
        if let Some(charset) = charset {
            content.set("charset", charset)?;
        } else {
            content.set("charset", Value::new_null(ctx.clone()))?;
        }
        content.into_value()
    } else {
        Value::new_null(ctx.clone())
    };
    object.set("contentType", content)?;
    object.set("truncated", response.truncated)?;
    object.set("body", value)?;
    object.set("headers", headers)?;
    ctx.globals().set("response", object)?;

    let record = Func::from(move |name: String, passed: bool, message: Option<String>| {
        let mut state = state.borrow_mut();
        if name.len() > TEST_TEXT || state.tests.len() >= TESTS {
            state.limit = Some("client.test limit exceeded");
            return false;
        }
        state.tests.push(TestResult {
            name,
            passed,
            message: message.map(|message| limited(&message, TEST_TEXT).to_owned()),
        });
        true
    });
    let install: Function = ctx.eval(
        r#"
        ((client, record) => {
            const text = String, ErrorType = Error;
            client.assert = (condition, message = "assertion failed") => {
                if (!condition) throw new ErrorType(text(message));
            };
            client.test = (name, callback) => {
                let passed = true, message;
                name = text(name);
                try { callback(); }
                catch (error) {
                    passed = false;
                    message = text(error?.message ?? error);
                }
                if (!record(name, passed, message)) throw new RangeError("test limit exceeded");
            };
        })
    "#,
    )?;
    install.call((ctx.globals().get::<_, Object>("client")?, record))
}

fn content_type(value: &str) -> (String, Option<&str>) {
    let mut parts = value.split(';');
    let mime = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
    let charset = parts
        .filter_map(|part| part.split_once('='))
        .find_map(|(key, value)| {
            key.trim()
                .eq_ignore_ascii_case("charset")
                .then(|| value.trim().trim_matches('"'))
        });
    (mime, charset)
}

fn header_values<'a>(headers: &'a HeaderMap, name: &str) -> impl Iterator<Item = String> + 'a {
    headers
        .get_all(name)
        .into_iter()
        .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
}

fn limited(text: &str, max: usize) -> &str {
    let mut len = text.len().min(max);
    while !text.is_char_boundary(len) {
        len -= 1;
    }
    &text[..len]
}
