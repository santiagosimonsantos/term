def event_state($event; $given):
    if (["working", "waiting", "error", "done"] | index($given)) != null then $given
    elif ["SessionStart", "UserPromptSubmit", "PreToolUse", "PostToolUse"] | index($event) then "working"
    elif ["Notification", "PermissionRequest"] | index($event) then "waiting"
    elif ["PostToolUseFailure", "Error"] | index($event) then "error"
    elif ["Stop", "SubagentStop", "SessionEnd", "agent-turn-complete"] | index($event) then "done"
    else null
    end;
(.hook_event_name // .type // .event // "") as $event |
(.state // "") as $given |
event_state($event; $given) as $state |
if $state == null then empty else
    {
        pane: ($pane | tonumber),
        agent: $agent,
        state: $state,
        since: (now | floor)
    }
    + (if $account == "" then {} else {account: $account} end)
    + (if (.model | type) == "string" and .model != "" then {model: .model} else {} end)
    + (if ((.effort // .effort_level) | type) == "string" and (.effort // .effort_level) != "" then {effort: (.effort // .effort_level)} else {} end)
    + (if ((.context_pct // .context_window.used_percentage) | type) == "number" and (.context_pct // .context_window.used_percentage) >= 0 and (.context_pct // .context_window.used_percentage) <= 100 then {context_pct: (.context_pct // .context_window.used_percentage)} else {} end)
    + (if (.cwd | type) == "string" and .cwd != "" then {cwd: .cwd} elif $cwd != "" then {cwd: $cwd} else {} end)
    + (if $branch == "" then {} else {branch: $branch} end)
end
