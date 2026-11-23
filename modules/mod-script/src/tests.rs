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
fn pcall_inside_loop_cannot_escape_timeout_and_next_command_runs() {
    let mut f = fixture(
        "pcall-loop",
        Some(
            r#"term.command("bad", "", function()
  while true do pcall(function() for i = 1, 1e9 do end end) end
end)
term.command("ok", "", function()
  local ok, err = pcall(error, "normal")
  if not ok and tostring(err):find("normal") then term.run("probe.ping") end
end)"#,
        ),
    );
    let t = Instant::now();
    f.run("lua.bad").unwrap();
    f.run("lua.ok").unwrap();
    let e = f.effects(2);
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    assert!(
        matches!(&e[0], Effect::Notify { body, .. } if body.contains("50 ms")),
        "{e:?}"
    );
    assert_eq!(e[1], run("probe.ping"));
}

#[test]
fn xpcall_inside_loop_cannot_escape_timeout_and_next_command_runs() {
    let mut f = fixture(
        "xpcall-loop",
        Some(
            r#"term.command("bad", "", function()
  while true do
    xpcall(function() for i = 1, 1e9 do end end, function() while true do end end)
  end
end)
term.command("ok", "", function()
  local ok, msg = xpcall(function() error("x") end, function(e) return "caught:" .. e end)
  if not ok and msg:find("caught:") then term.run("probe.ping") end
end)"#,
        ),
    );
    let t = Instant::now();
    f.run("lua.bad").unwrap();
    f.run("lua.ok").unwrap();
    let e = f.effects(2);
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    assert!(
        matches!(&e[0], Effect::Notify { body, .. } if body.contains("50 ms")),
        "{e:?}"
    );
    assert_eq!(e[1], run("probe.ping"));
}

#[test]
fn infinite_loop_in_on_callback_is_cut_and_next_command_runs() {
    let mut f = fixture(
        "on-loop",
        Some(
            r#"term.on("pane.opened", function()
  while true do pcall(function() for i = 1, 1e9 do end end) end
end)
term.command("ok", "", function() term.run("probe.ping") end)"#,
        ),
    );
    let t = Instant::now();
    f.publish("pane.opened", Value::Null);
    f.run("lua.ok").unwrap();
    let e = f.effects(2);
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    assert!(
        matches!(&e[0], Effect::Notify { body, .. } if body.contains("50 ms")),
        "{e:?}"
    );
    assert_eq!(e[1], run("probe.ping"));
}

#[test]
fn reload_stops_previous_lua_thread_even_mid_loop() {
    let mut f = fixture(
        "reload-stop",
        Some(
            r#"term.command("spin", "", function()
  term.notify("started", "")
  while true do pcall(function() for i = 1, 1e9 do end end) end
end)"#,
        ),
    );
    let old_stop = f.module.worker.as_ref().unwrap().stop.clone();
    assert!(Arc::strong_count(&old_stop) >= 2);
    f.run("lua.spin").unwrap();
    std::thread::sleep(Duration::from_millis(10));

    std::fs::write(
        f.dir.join("init.lua"),
        r#"term.command("b", "", function() term.run("probe.b") end)"#,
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
    let t = Instant::now();
    f.module.start(&Value::Null, &mut cx);
    assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    assert_eq!(Arc::strong_count(&old_stop), 1);

    f.run("lua.b").unwrap();
    assert_eq!(f.effects(1), [run("probe.b")]);
}

#[test]
fn memory_limit_cuts_string_rep_and_pcall_within_one_second() {
    let mut f = fixture(
        "mem-rep",
        Some(
            r#"term.command("rep", "", function()
  local s = string.rep("x", 2^30)
  while true do s = s .. s end
end)
term.command("pcall_rep", "", function()
  while true do
    pcall(function()
      local s = string.rep("x", 2^30)
      while true do s = s .. s end
    end)
  end
end)
term.command("ok", "", function() term.run("probe.ping") end)"#,
        ),
    );
    let t = Instant::now();
    f.run("lua.rep").unwrap();
    f.run("lua.pcall_rep").unwrap();
    f.run("lua.ok").unwrap();
    let e = f.effects(2);
    assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    assert!(
        matches!(&e[0], Effect::Notify { body, .. } if body.contains("memory")),
        "{e:?}"
    );
    assert_eq!(e[1], run("probe.ping"));
}

#[test]
fn memory_limit_cuts_gigabyte_string_format_within_one_second() {
    let mut f = fixture(
        "mem-format",
        Some(
            r#"term.command("fmt", "", function()
  local chunk = string.rep("x", 1024 * 1024)
  local a = {}
  for i = 1, 1024 do a[i] = chunk end
  string.format(string.rep("%s", 1024), table.unpack(a))
end)
term.command("ok", "", function() term.run("probe.ping") end)"#,
        ),
    );
    let t = Instant::now();
    f.run("lua.fmt").unwrap();
    f.run("lua.ok").unwrap();
    let e = f.effects(2);
    assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    assert!(
        matches!(&e[0], Effect::Notify { body, .. } if body.contains("memory")),
        "{e:?}"
    );
    assert_eq!(e[1], run("probe.ping"));
}

#[test]
fn coroutine_resume_and_wrap_loops_are_cut_and_next_command_runs() {
    let mut f = fixture(
        "coro-loop",
        Some(
            r#"term.command("resume", "", function()
  while true do
    coroutine.resume(coroutine.create(function() for i = 1, 1e9 do end end))
  end
end)
term.command("wrap", "", function()
  coroutine.wrap(function() while true do end end)()
end)
term.command("ok", "", function() term.run("probe.ping") end)"#,
        ),
    );
    let t = Instant::now();
    f.run("lua.resume").unwrap();
    f.run("lua.wrap").unwrap();
    f.run("lua.ok").unwrap();
    let e = f.effects(2);
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    assert!(
        matches!(&e[0], Effect::Notify { body, .. } if body.contains("50 ms")),
        "{e:?}"
    );
    assert_eq!(e[1], run("probe.ping"));
}

#[test]
#[ignore]
fn bench_hook_overhead_1e8() {
    let code = "for i = 1, 100000000 do end";
    let plain = Lua::new();
    let t0 = Instant::now();
    plain.load(code).exec().unwrap();
    let without = t0.elapsed();

    let hooked = Lua::new();
    let budget = Arc::new(Budget::new(Arc::new(AtomicBool::new(false))));
    *budget.deadline.lock().unwrap() = Instant::now() + Duration::from_secs(60);
    let b = budget.clone();
    hooked
        .set_global_hook(
            HookTriggers::new().every_nth_instruction(1000),
            move |_, _| {
                b.check()?;
                Ok(VmState::Continue)
            },
        )
        .unwrap();
    let t1 = Instant::now();
    hooked.load(code).exec().unwrap();
    let with = t1.elapsed();
    let pct = (with.as_secs_f64() / without.as_secs_f64() - 1.0) * 100.0;
    println!(
        "1e8_without_hook_ms={:.2} 1e8_with_hook_ms={:.2} overhead_pct={:.2}%",
        without.as_secs_f64() * 1000.0,
        with.as_secs_f64() * 1000.0,
        pct
    );
}

#[test]
fn without_init_lua_the_module_is_inert() {
    let mut f = fixture("none", None);
    assert!(f.module.worker.is_none());
    assert!(f.run("lua.x").is_err());
    f.publish("pane.opened", Value::Null);
    assert!(f.wakes.try_recv().is_err());
}
