; Imports reach through a module that exports what it imports.
(defmodule A (export ?ALL))
(defmodule B (import A ?ALL) (export ?ALL))
(defmodule C (import B ?ALL))
(deftemplate C::t (slot c))
(deftemplate A::t (slot a))
