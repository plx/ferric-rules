; A method cannot extend an imported generic function.
(defmodule A (export ?ALL))
(defmethod A::f ((?x INTEGER)) a)
(defmodule B (import A ?ALL))
(defmethod B::f ((?x SYMBOL)) b)
