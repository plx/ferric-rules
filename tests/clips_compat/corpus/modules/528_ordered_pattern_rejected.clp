; The first use of an ordered relation gives the module an implied deftemplate.
(defmodule A (export ?ALL))
(defmodule B (import A ?ALL))
(deffacts B::d (p 1))
(defrule A::r (p ?x) =>)
