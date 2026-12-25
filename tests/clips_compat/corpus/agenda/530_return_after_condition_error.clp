; A `return` removes the focus of its rule even after the condition of its `if` has
; led to an error in a condition. The run stops all the same.
(defmodule MAIN (export ?ALL))
(deftemplate item (slot v))
(deftemplate go (slot v))
(defrule outer (go (v ?x)) => (printout t "outer " ?x crlf))
(defmodule M (import MAIN ?ALL))
(defrule positive (item (v ?x&:(> ?x 0))) =>)
(defrule if (declare (salience 10)) (go (v if)) => (if (assert (item (v a))) then (return)) (printout t "never" crlf))
(defrule nested (declare (salience 10)) (go (v nested)) => (if (assert (item (v b))) then (if TRUE then (return))) (printout t "never" crlf))
(defrule list (declare (salience 10)) (go (v list)) => (progn$ (?i (create$ (assert (item (v c))) 2)) (return)) (printout t "never" crlf))
(defrule loop (declare (salience 10)) (go (v loop)) => (while TRUE do (if (assert (item (v d))) then (return))) (printout t "never" crlf))
(defrule not (declare (salience 10)) (go (v not)) => (if (assert (item (v e))) then (assert (go (v after)))) (return))
(defrule next (go (v ?x)) => (printout t "next " ?x crlf))
