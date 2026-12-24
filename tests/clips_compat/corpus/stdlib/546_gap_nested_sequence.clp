; When a call expands an operand, CLIPS also expands all those nested in its other
; operands, before the call. The condition and the actions are operands of a query.
(deftemplate item (slot v))
(defglobal ?*g* = (create$ 0) ?*items* = (create$ item))
(deffacts start (item (v 1)) (item (v 2)) (item (v 3)))
(defrule call
   (declare (salience 3))
   =>
   (printout t (create$ $?*g* (progn (bind ?*g* 9 9) (create$ $?*g*))) crlf)
   (bind ?*g* (create$ 0)))
(defrule actions
   (declare (salience 2))
   =>
   (do-for-all-facts ((?i $?*items*)) TRUE
      (bind ?*g* $?*g* ?i:v)
      (printout t ?*g* (create$ $?*g*) crlf)))
(defrule condition
   (declare (salience 1))
   =>
   (bind ?*g* (create$ 1))
   (printout t (length$ (find-all-facts ((?i $?*items*)) (and (bind ?*g* ?i:v ?i:v) (= ?i:v $?*g*)))) crlf))
(defrule without
   =>
   (bind ?*g* (create$ 0))
   (do-for-all-facts ((?i item)) TRUE
      (bind ?*g* $?*g* ?i:v)
      (printout t ?*g* (create$ $?*g*) crlf)))
