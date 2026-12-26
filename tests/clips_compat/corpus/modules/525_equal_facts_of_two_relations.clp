; Equal facts of two relations are no duplicates of each other.
(defmodule A (export deftemplate p))
(deffacts A::d (p 1))
(defmodule B)
(deffacts B::d (p 1))
(defrule B::see (p ?x) => (printout t "B " ?x crlf))
(defmodule C (import A deftemplate p))
(deffacts C::d (p 1) (p 2))
