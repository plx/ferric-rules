; A pattern with a call hands its address to later conditions, for each split.
(deffunction big (?x) (> ?x 0))
(defrule join ?f <- (a ?x&:(big ?x)) (b ?f) => (printout t "join " ?x crlf))
(defrule split ?f <- (s $? ?x&:(big ?x) $?) (b ?f) => (printout t "split " ?x crlf))
(defrule lacks ?f <- (a ?x&:(big ?x)) (not (b ?f)) => (printout t "lacks " ?x crlf))
(defrule call ?f <- (a ?x) (b ?g&:(eq ?g (progn ?f))) => (printout t "call " ?x crlf))
(defrule group ?f <- (a ?x) (not (and (b ?y) (test (eq ?y (progn ?f)))))
  => (printout t "group " ?x crlf))
(defrule seed (declare (salience 10)) =>
  (bind ?first (assert (a 1)))
  (assert (a 2))
  (bind ?second (assert (s 0 3 4)))
  (assert (b ?first))
  (assert (b ?second)))
