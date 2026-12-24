; A top-level expression reads globals and builds constructs in the module that
; is current when it reaches them, which its own `clear` and `build` change.
; `bind` sets the global it named when the command was read. See the commands of
; this case in manifest.json.
(defmodule A)
(defglobal A ?*g* = 1)
