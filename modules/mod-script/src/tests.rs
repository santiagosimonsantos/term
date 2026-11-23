use std::sync::mpsc::{self, Receiver};

use super::*;

struct Fixture {
    module: ScriptModule,
    wakes: Receiver<()>,
    dir: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fixture(name: &str, src: Option<&str>) -> Fixture {
    let dir = std::env::temp_dir().join(format!("mod-script-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    if let Some(src) = src {
        std::fs::write(dir.join("init.lua"), src).unwrap();
    }
    let (tx, wakes) = mpsc::channel();
    let mut module = ScriptModule::new(dir.join("init.lua"));
    let mut cx = Ctx::new(
        None,
        false,
        Waker::new(move || {
            let _ = tx.send(());
        }),
    );
    module.start(&Value::Null, &mut cx);
    assert!(cx.take_effects().is_empty());
    Fixture { module, wakes, dir }
}

impl Fixture {
    fn effects(&mut self, n: usize) -> Vec<Effect> {
        let mut out = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while out.len() < n {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(self.wakes.recv_timeout(left).is_ok(), "got only {out:?}");
            let mut cx = Ctx::new(None, false, Waker::new(|| {}));
            self.module.on_bus(&bus(SYNC, Value::Null), &mut cx);
            out.extend(cx.take_effects());
        }
        out
    }

    fn run(&mut self, line: &str) -> Result<(), String> {
        let mut cx = Ctx::new(None, false, Waker::new(|| {}));
        self.module.command(&Command::parse(line).unwrap(), &mut cx)
    }

    fn publish(&mut self, name: &str, payload: Value) {
        let mut cx = Ctx::new(None, false, Waker::new(|| {}));
        self.module.on_bus(&bus(name, payload), &mut cx);
    }
}

fn bus(name: &str, payload: Value) -> BusEvent {
    BusEvent {
        name: name.into(),
        payload,
    }
}

fn run(line: &str) -> Effect {
    Effect::Run(Command::parse(line).unwrap())
}

#[test]
fn lua_command_runs_with_its_arguments() {
    let mut f = fixture(
        "command",
        Some(
            r#"term.command("hola", "saluda", function(args) term.run("probe.ping " .. args[1] .. " " .. #args) end)"#,
        ),
    );
    f.run("lua.hola x y").unwrap();
    assert_eq!(f.effects(1), [run("probe.ping x 2")]);
    let err = f.run("lua.nope").unwrap_err();
    assert!(err.contains("lua.hola (saluda)"), "{err}");
}

#[test]
fn on_receives_published_events_as_tables() {
    let mut f = fixture(
        "on",
        Some(
            r#"term.on("pane.opened", function(p)
  local flag = p.ok and "t" or "f"
  local nilv = p.missing == nil and "n" or "x"
  term.notify("abierto", string.upper(p.title) .. p.n .. #p.list .. flag .. nilv .. math.floor(os.clock() * 0))
end)"#,
        ),
    );
    f.publish("pane.other", serde_json::json!({}));
    f.publish(
        "pane.opened",
        serde_json::json!({"title": "a", "n": 2, "list": [1, 2, 3], "ok": true, "missing": null}),
    );
    assert_eq!(
        f.effects(1),
        [Effect::Notify {
            title: "abierto".into(),
            body: "A23tn0".into(),
            slot: None
        }]
    );
}

#[test]
fn key_asks_for_a_runtime_binding() {
    let mut f = fixture("key", Some(r#"term.key("ctrl+k", "probe.ping now")"#));
    assert_eq!(
        f.effects(1),
        [Effect::BindKey(
            KeyChord::parse("ctrl+k").unwrap(),
            Command::parse("probe.ping now").unwrap()
        )]
    );
}

#[test]
fn infinite_loop_is_cut_and_notified_once() {
    let mut f = fixture(
        "loop",
        Some(
            r#"term.command("loop", "", function() while true do end end)
term.command("ok", "", function() term.run("probe.ping") end)"#,
        ),
    );
    let t = Instant::now();
    f.run("lua.loop").unwrap();
    f.run("lua.loop").unwrap();
    f.run("lua.ok").unwrap();
    let e = f.effects(2);
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    let Effect::Notify { body, .. } = &e[0] else {
        panic!("{e:?}")
    };
    assert!(body.contains("50 ms"), "{body}");
    assert_eq!(e[1], run("probe.ping"));
}

#[test]
fn reload_starts_a_fresh_state_and_asks_for_keys_again() {
    let mut f = fixture(
        "reload",
        Some(r#"term.command("a", "", function() end) term.key("ctrl+k", "probe.a")"#),
    );
    assert_eq!(f.effects(1).len(), 1);
    std::fs::write(
        f.dir.join("init.lua"),
        r#"term.command("b", "", function() term.run("probe.b") end) term.key("ctrl+j", "probe.b")"#,
    )
    .unwrap();
    let (tx, wakes) = mpsc::channel();
    f.wakes = wakes;
    let mut cx = Ctx::new(
        None,
        false,
        Waker::new(move || {
            let _ = tx.send(());
        }),
    );
    f.module.start(&Value::Null, &mut cx);
    assert_eq!(
        f.effects(1),
        [Effect::BindKey(
            KeyChord::parse("ctrl+j").unwrap(),
            Command::parse("probe.b").unwrap()
        )]
    );
    assert!(f.run("lua.a").is_err());
    f.run("lua.b").unwrap();
    assert_eq!(f.effects(1), [run("probe.b")]);
}

#[test]
fn without_init_lua_the_module_is_inert() {
    let mut f = fixture("none", None);
    assert!(f.module.worker.is_none());
    assert!(f.run("lua.x").is_err());
    f.publish("pane.opened", Value::Null);
    assert!(f.wakes.try_recv().is_err());
}
