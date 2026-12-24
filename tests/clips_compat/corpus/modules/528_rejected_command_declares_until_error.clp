; A rejected command declares only the relations that it names before the error,
; so B can define a deftemplate for one that comes after it.
(defmodule A (export ?ALL))
(deftemplate A::t (slot n))
(defmodule B (import A ?ALL))
