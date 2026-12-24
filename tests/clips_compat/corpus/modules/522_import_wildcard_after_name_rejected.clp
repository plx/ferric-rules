; ?ALL cannot follow a name.
(defmodule A (export ?ALL))
(deftemplate A::x (slot a))
(defmodule E (import A deftemplate x ?ALL))
