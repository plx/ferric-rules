; B does not import `initial-fact`. Its own is an ordered relation like any other, with
; fields and without a fact after a reset. A and C have that of MAIN.
(defmodule MAIN (export deftemplate initial-fact))
(defmodule A (import MAIN deftemplate initial-fact) (export deftemplate initial-fact))
(defrule A::see (initial-fact) => (printout t "A" crlf))
(defmodule C (import A deftemplate initial-fact))
(defrule C::see (initial-fact) => (printout t "C" crlf))
(defmodule B)
(defrule B::none (not (initial-fact $?)) => (printout t "B none" crlf))
(defrule B::see ?f <- (initial-fact $?x) => (printout t "B " ?x crlf) (retract ?f))
(defrule MAIN::go => (focus A B C))
