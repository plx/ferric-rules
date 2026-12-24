; A return on the RHS also removes the rule's module from the focus stack.
(defmodule A)
(defrule A::first (declare (salience 1)) => (printout t "first" crlf) (return) (printout t "never" crlf))
(defrule A::second => (printout t "second" crlf))
(defrule MAIN::start (declare (salience 10)) => (focus A))
(defrule MAIN::main => (printout t "main " (get-focus-stack) crlf))
