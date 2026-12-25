; Modules share an ordered relation that one of them names first and exports, and the
; others import. Each then matches the facts that any of them asserts. The relations
; of WORK and CHECK that have names of their own stay apart.
(defmodule MAIN (export deftemplate ?ALL))
(deffacts MAIN::start (task 1) (task 2))
(defrule MAIN::first => (focus WORK CHECK))
(defrule MAIN::report (done ?x) => (printout t "MAIN done " ?x crlf))
(defmodule WORK (import MAIN deftemplate task done))
(defrule WORK::run (task ?x) => (assert (done ?x) (work-note ?x)))
(defrule WORK::own (work-note ?x) => (printout t "WORK note " ?x crlf))
(defmodule CHECK (import MAIN deftemplate ?ALL))
(defrule CHECK::again (done ?x) => (assert (done ?x) (check-note ?x)))
(defrule CHECK::own (check-note ?x) => (printout t "CHECK note " ?x crlf))
(defrule CHECK::seen (task ?x) (done ?x) => (printout t "CHECK done " ?x crlf))
