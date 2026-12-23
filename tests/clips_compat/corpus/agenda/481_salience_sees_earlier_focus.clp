;; Defining an auto-focus rule pushes its module, which a later salience sees.
;; Level: interaction
;; Covers: salience, salience-expression, auto-focus, get-focus, source-order
(defmodule M (export ?ALL))
(defrule M::early (declare (auto-focus TRUE)) => (printout t early crlf))
(defrule M::late (declare (salience (if (eq (get-focus) M) then 5 else -5)))
  => (printout t late crlf))
