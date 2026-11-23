# mod-inbox

Vigila los ficheros indicados en `[modules.inbox]` (`bus` y `orq`) en modo solo lectura y publica `inbox.changed` (`{"<destinatario>": n}`) al cambiar, contando por agente con el cursor raíz `<agente>` de `cursors/` (como `./bus status`, sin cursores por instancia `@cwd`).
