; After a top-level `reset` MAIN is the current module, so the rest of the same
; command no longer sees the global of the module it was read in.
(defmodule A)
(defglobal A ?*g* = 1)
