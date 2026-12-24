; CLIPS knows nothing of the value of a query with an expanded operand until it runs.
(deftemplate item (slot v))
(deftemplate number (slot n (type NUMBER)))
(defglobal ?*items* = (create$ item) ?*yes* = (create$ TRUE))
(deffacts start (item (v 1)))
(defrule unreached
   (declare (salience 2))
   =>
   (printout t (if FALSE then (abs (any-factp ((?i $?*items*)) TRUE)) else "not abs") crlf)
   (printout t (if FALSE then (abs (find-all-facts ((?i item)) $?*yes*)) else "not abs") crlf)
   (if FALSE then (assert (number (n (any-factp ((?i item item (expand$ ?*items*))) TRUE)))))
   (progn$ (?i (find-all-facts ((?i $?*items*)) TRUE)) (printout t ?i crlf)))
(defrule iterates
   (declare (salience 1))
   =>
   (progn$ (?i (any-factp ((?i $?*items*)) TRUE)) (printout t never crlf)))
(defrule asserts
   =>
   (assert (item (v (find-fact ((?i $?*items*)) TRUE)))))
