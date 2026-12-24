; A local is visible in its whole construct, a query member only in its query.
(deftemplate p (slot n))
(deffacts d (p (n 1)) (p (n 2)) (a 7))
(deffunction prev ()
  (loop-for-count (?i 1 3) do
    (if (> ?i 1) then (printout t "f" ?prev " "))
    (bind ?prev ?i))
  ?prev)
(defmethod count-up ((?x INTEGER))
  (while (< ?x 3) do (bind ?x (+ ?x 1)) (bind ?seen ?x))
  (if FALSE then (printout t ?later) (bind ?later 1))
  ?seen)
(defrule loop (declare (salience 4)) =>
  (loop-for-count (?i 1 3) do
    (if (> ?i 1) then (printout t "r" ?prev " "))
    (bind ?prev ?i))
  (if FALSE then (printout t ?z))
  (bind ?z end)
  (printout t ?prev " " ?z crlf))
(defrule callables (declare (salience 3)) =>
  (printout t (prev) " " (count-up 1) crlf))
(defrule compact (declare (salience 2)) ?x <- (p (n 2)) =>
  (bind ?x:n 5)
  (printout t ?x:n)
  (do-for-fact ((?x p)) (= ?x:n 1)
    (do-for-all-facts ((?y p)) (<= ?x:n ?y:n) (printout t " " ?x:n ?y:n)))
  (printout t crlf))
(defrule pattern (declare (salience 1)) (a ?x:n) => (printout t ?x:n crlf))
