; Only a pattern's own address is checked against its template at load. Any
; other target, and any value that CLIPS cannot tell, waits for the action.
(deftemplate item (slot n (type INTEGER) (range 1 5)) (multislot m (cardinality 0 2)))
(deffacts d (item (n 1) (m a)) (list b c) (index 1))
(deffunction change (?f) (if FALSE then (modify ?f (n 99) (count 1)) else (modify ?f (n 2))))
(defrule copy ?f <- (item) (never) => (bind ?g ?f) (modify ?g (n 99)))
(defrule member ?f <- (item) (never) => (do-for-fact ((?f item)) TRUE (modify ?f (n 99))))
(defrule loop ?f <- (item) (never) => (progn$ (?f (create$ 1)) (modify ?f (n 99))))
(defrule ordered ?f <- (never) => (modify ?f (n 99)))
(defrule unknown ?f <- (item) (never ?x) => (modify ?f (n ?x)) (duplicate ?f (n (+ 1 98))))
(defrule go (declare (salience 2)) ?i <- (index ?x) (list $?l) ?f <- (item (n 1)) =>
  (retract ?i)
  (modify ?f (n (length$ ?l)) (m $?l)))
(defrule by-index (declare (salience 1)) ?f <- (item (n 2) (m b c)) =>
  (bind ?i (fact-index ?f))
  (change (modify ?i (m (nth$ 1 (create$ z)) y))))
(defrule show (declare (salience -1)) (item (n ?n) (m $?m)) => (printout t ?n " " ?m crlf))
