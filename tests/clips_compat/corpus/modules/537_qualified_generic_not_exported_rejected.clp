; The export of deffunctions does not cover a generic function.
(defmodule B (export deffunction ?ALL))
(defmethod B::hidden () 1)
(defrule MAIN::r (test (eq (B::hidden) 1)) =>)
