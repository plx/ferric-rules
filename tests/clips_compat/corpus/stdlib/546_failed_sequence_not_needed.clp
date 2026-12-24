; Without a multifield, $?*g* is an error only for a call that evaluates this argument.
(deftemplate item (slot v))
(defglobal ?*one* = 1 ?*two* = 2 ?*pair* = (create$ 1 2))
(deffunction show (?x) (printout t "show " ?x crlf) ?x)
(defmethod kind ((?x INTEGER (or (= ?x 1) $?*one*))) one)
(defrule short
   =>
   (printout t (or TRUE $?*one*) (and FALSE $?*one*) (eq 1 2 $?*one*) (neq 1 1 $?*one*) crlf)
   (printout t (< 2 1 $?*one*) (or (< $?*pair*) $?*one*) crlf)
   (printout nil $?*one*)
   (printout t (kind 1) (if (or TRUE $?*one*) then yes else no) crlf))
(defrule order
   (declare (salience -1))
   =>
   (printout t (or (show 1) $?*one* (expand$ (create$ (show 2))) $?*two* (expand$ (create$ (show 3)))) crlf))
(defrule query
   (declare (salience -2))
   =>
   (printout t (any-factp ((?i item)) $?*one*) (find-all-facts ((?i item)) $?*one*) crlf)
   (do-for-all-facts ((?i item)) $?*one* (printout t never crlf))
   (assert (n 1)))
(defrule condition (n ?x&:(or (= ?x 1) $?*one*)) (test (or (= ?x 1) $?*one*)) => (printout t "condition " ?x crlf))
