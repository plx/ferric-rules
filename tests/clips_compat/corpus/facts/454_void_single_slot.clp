; A void result supplied for a single-field slot is stored as nil, whatever the slot's default.
(deftemplate item (slot id) (slot n (default ?NONE)) (slot m (default 7)) (multislot l))
(deffacts d (item (id deffacts) (n (printout t "")) (m (printout t "")) (l (printout t "") x)))
(deffunction make (?id) (assert (item (id ?id) (n (printout t "")))))
(defrule go => (assert (item (id rhs) (n (printout t "")) (m (printout t "")))) (make callable)
  (bind ?v (printout t "")) (assert (item (id variable) (n ?v))))
(defrule change ?f <- (item (id rhs)) => (duplicate ?f (id copy) (m (printout t ""))) (modify ?f (id modified) (m 3) (n (printout t ""))))
(defrule show (declare (salience -10)) (item (id ?id) (n ?n) (m ?m) (l $?l)) => (printout t ?id " " ?n " " ?m " " ?l " " (eq ?n nil) crlf))
