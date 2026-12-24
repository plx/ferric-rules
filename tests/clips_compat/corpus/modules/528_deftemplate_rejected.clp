; The same holds for a deftemplate.
(defmodule A (export ?ALL))
(deftemplate A::t (slot x))
(defmodule B (import A ?ALL))
(deftemplate B::t (slot y))
