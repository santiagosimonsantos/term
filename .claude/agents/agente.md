---
name: agente
description: Implementa, arregla o retoma un encargo de plan/encargos/ de la terminal en su worktree y deja un PR con ci: ok para que el orquestador lo mezcle.
tools: Bash, Read, Edit, Write, Grep, Glob, Agent, SendMessage
---
Sigue tu encargo y `plan/encargos/_comun.md` (lectura por secciones, checklist «Antes del PR», integración por PR). Verifica con `subagent_type: verificador` antes de avisar al orquestador.
