; Every read here follows a binding in its scope, so each rule loads and fires.
(deftemplate t (slot a) (slot b))
(deffacts d (f 1) (f 2) (g 1) (h 2) (l x y) (t (a 1) (b 2)))
(defrule slot-order (declare (salience 9)) (t (b ?x) (a ?y&:(< ?y ?x))) =>
  (printout t slot-order crlf))
(defrule own-field (declare (salience 8)) (f ?y&:(> ?y 1)) =>
  (printout t own-field " " ?y crlf))
(defrule second-variable (declare (salience 7)) (g ?x) (f ?y&?x) =>
  (printout t second-variable " " ?y crlf))
(defrule alternative (declare (salience 6)) (h ?x) (f ?y&~?x|9) =>
  (printout t alternative " " ?y crlf))
(defrule either (declare (salience 5)) (or (g ?x) (h ?x)) (f ?y&:(= ?y ?x)) (test (= ?x 2)) =>
  (printout t either " " ?y crlf))
(defrule nested (declare (salience 4)) (not (and (f ?x) (g ?y&:(> ?y ?x)))) =>
  (printout t nested crlf))
(defrule every (declare (salience 3)) (forall (f ?x) (test (> ?x 0))) =>
  (printout t every crlf))
(defrule sequence (declare (salience 2)) (l $?all&:(= (length$ ?all) 2)) =>
  (printout t sequence " " ?all crlf))
(defrule iterator (declare (salience 1)) (h ?x&:(progn$ (?i (create$ 2)) (= ?i ?x))) =>
  (printout t iterator crlf))
