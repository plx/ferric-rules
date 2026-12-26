; Focus stack drives module execution order.
; MAIN fires first (default focus), then focus is pushed to A, then B.
; A and B import `initial-fact`, which belongs to MAIN.
(defmodule MAIN (export deftemplate initial-fact))
(defmodule A (import MAIN deftemplate initial-fact))
(defmodule B (import MAIN deftemplate initial-fact))

(deffacts MAIN::startup (go))

(defrule MAIN::start
    (go)
    =>
    (focus A)
    (printout t "MAIN" crlf))

(defrule A::do-a
    (initial-fact)
    =>
    (focus B)
    (printout t "A" crlf))

(defrule B::do-b
    (initial-fact)
    =>
    (printout t "B" crlf))
