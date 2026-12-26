; The initializers of A and B assert equal facts of two relations. What the initializer
; of B calls belongs to A.
(defmodule A (export deffunction ?ALL))
(deffunction A::add (?x) (assert (p ?x)) ?x)
(defglobal A ?*a* = (add 1))
(defmodule B (import A deffunction ?ALL))
(defglobal B ?*b* = (progn (assert (p 1)) (add 2)))
(defrule A::see (p ?x) => (printout t "A " ?x crlf))
(defrule B::see (p ?x) => (printout t "B " ?x crlf))
(defrule MAIN::go => (focus A B))
