; A focus command or a limited run leaves the module that fires next current for
; later commands. A finished run leaves the module of its last focus. Exhausted
; focuses are popped when the run stops, not when the next one starts.
(defmodule MAIN (export ?ALL))
(defrule m1 (declare (salience 1)) => (focus A) (printout t "m1" crlf))
(defrule m2 => (printout t "m2" crlf))
(defmodule A (import MAIN ?ALL))
(defrule a1 (declare (salience 1)) => (printout t "a1" crlf))
(defrule a2 => (printout t "a2" crlf))
(defrule a3 (declare (salience -1)) => (halt) (printout t "a3" crlf))
