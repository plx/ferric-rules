; A rule is no construct that a module can import.
(defmodule A (export ?ALL))
(defmodule B (import A defrule ?ALL))
