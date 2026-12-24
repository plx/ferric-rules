; The focus stack is empty after a run that ended by itself.
(defmodule A)
(defrule MAIN::r => (printout t "r" crlf))
(defrule A::a => (printout t "a " (get-focus) crlf))
