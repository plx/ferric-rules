; The call runs up to the argument that has no multifield to supply, if the number of
; arguments is right.
(deftemplate item (slot v))
(defglobal ?*one* = 1 ?*facts* = (create$) ?*modules* = (create$ MAIN))
(deffunction half (?x) (/ ?x 2))
(deffunction show (?x) (printout t "show " ?x crlf) ?x)
(deffacts start (item (v 1)) (item (v 2)))
(defrule prefix
   (declare (salience 10))
   =>
   (printout t "prefix " $?*one* " rest" crlf)
   (printout t never crlf))
(defrule before
   (declare (salience 9))
   =>
   (create$ (show 1) $?*one* (show 2))
   (printout t never crlf))
(defrule retracts
   (declare (salience 8))
   ?f <- (item (v 1))
   =>
   (bind ?*facts* (create$ ?f))
   (retract $?*one* $?*facts*)
   (printout t never crlf))
(defrule focuses
   (declare (salience 7))
   =>
   (focus $?*one* $?*modules*)
   (printout t never crlf))
(defrule queries
   (declare (salience 6))
   =>
   (do-for-all-facts ((?f item)) $?*one* (printout t never crlf))
   (printout t never crlf))
(defrule queries-nothing
   (declare (salience 5))
   =>
   (do-for-all-facts ((?f item (expand$ ?*one*))) TRUE (printout t never crlf))
   (printout t never crlf))
(defrule counts
   (declare (salience 4))
   =>
   (half (show 3) $?*modules*)
   (printout t never crlf))
(defrule nested
   (declare (salience 3))
   =>
   (printout t (or TRUE (expand$ (create$ (half x)))) crlf)
   (printout t (create$ (expand$ (create$ (half x)))) crlf)
   (printout t never crlf))
(defrule binds
   (declare (salience 2))
   =>
   (bind ?*facts* 1 $?*one*)
   (printout t never crlf))
(defrule matches
   (declare (salience 1))
   =>
   (assert (n 1) (n 2))
   (printout t never crlf))
(defrule condition (n ?x&:(or (= ?x 1) $?*one*)) => (printout t "condition " ?x crlf))
