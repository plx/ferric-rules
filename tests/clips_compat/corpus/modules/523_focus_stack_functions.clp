; pop-focus and clear-focus-stack, also on an empty stack.
(defmodule A)
(defmodule B)
(defrule MAIN::r (declare (salience 2)) =>
  (focus A B)
  (printout t (pop-focus) (get-focus) (get-current-module) (get-focus-stack) crlf)
  (focus B)
  (clear-focus-stack)
  (printout t (get-focus-stack) (get-focus) (pop-focus) (get-current-module) crlf))
(defrule MAIN::s (declare (salience 1)) => (printout t (pop-focus) (get-focus-stack) crlf))
(defrule MAIN::t => (printout t (get-focus-stack) crlf))
(defrule A::never => (printout t "never" crlf))
