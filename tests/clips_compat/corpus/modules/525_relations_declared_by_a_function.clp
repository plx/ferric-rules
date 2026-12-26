; A function that is never called can declare the relations that others import by name.
; `note` is no such relation, so that that of WORK stays apart.
(defmodule MAIN (export deftemplate task done))
(deffunction MAIN::relations () (assert (task) (done)))
(defmodule WORK (import MAIN deftemplate task done))
(defrule WORK::run (declare (auto-focus TRUE)) (task ?x) => (assert (done ?x) (note ?x)))
(defrule MAIN::end (done ?x) => (printout t "done " ?x crlf))
(defrule MAIN::note (note ?x) => (printout t "note " ?x crlf))
(deffacts MAIN::start (task 1))
