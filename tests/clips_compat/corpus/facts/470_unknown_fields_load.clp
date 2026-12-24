; What CLIPS cannot tell at load is left to the values, which are valid here.
(deftemplate item (slot n (type INTEGER) (range 1 5)) (multislot m (type INTEGER) (cardinality 2 3)))
(deffunction number () 3)
(defglobal ?*g* = 4)
(deffacts d
  (list 1 2)
  (item (n (+ 1 1)) (m (+ 1 2) 4))
  (item (n (nth$ 1 (create$ 5))) (m (create$ 1 2 3))))
(defrule make (list $?x) =>
  (assert (item (n (number)) (m 1 $?x)))
  (assert (item (n ?*g*) (m (number) (nth$ 1 ?x))))
  (assert (item (n (length$ ?x)) (m (create$ 7 8)))))
(defrule show (declare (salience -1)) =>
  (do-for-all-facts ((?i item)) TRUE (printout t ?i:n " " ?i:m crlf)))
