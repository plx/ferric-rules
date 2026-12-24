; g is a generic function and no deffunction.
(defmodule A (export ?ALL))
(defmethod A::g ((?x INTEGER)) ?x)
(defmodule C (import A deffunction g))
