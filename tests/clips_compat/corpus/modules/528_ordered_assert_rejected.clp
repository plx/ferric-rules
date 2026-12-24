; An assertion uses its relation too, wherever it is written.
(defmodule A (export ?ALL))
(defmodule B (import A ?ALL))
(defrule B::r (p ?x) =>)
(deffunction A::f () (if TRUE then (assert (p 1))))
