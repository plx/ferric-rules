; The initial fact activates `B::start`, which selects B. The other deffacts of MAIN do not
; select MAIN again, so the string means the relation of B.
(defmodule MAIN (export deftemplate initial-fact))
(defmodule B (import MAIN deftemplate initial-fact))
(defrule B::start (declare (auto-focus TRUE)) (initial-fact) => (printout t "start" crlf))
(deffacts MAIN::d (said (assert-string "(p 1)") (get-current-module)))
(defrule B::p (p ?x) => (printout t "B p " ?x crlf))
(defrule MAIN::p (p ?x) => (printout t "MAIN p " ?x crlf))
(defrule MAIN::said (said ? ?module) => (printout t "said in " ?module crlf))
