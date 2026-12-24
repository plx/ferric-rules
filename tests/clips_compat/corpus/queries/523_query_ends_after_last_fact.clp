; A query that retracts or modifies the last fact of its template ends there,
; even if its body asserts another one.
(deftemplate counter (slot n))
(deftemplate t (slot n))
(deffacts d (counter (n 1)) (t (n 1)))
(defrule modify-only (declare (salience 2)) =>
   (do-for-all-facts ((?c counter)) TRUE (modify ?c (n (+ ?c:n 1))))
   (do-for-all-facts ((?c counter)) TRUE (printout t "n=" ?c:n crlf)))
(defrule retract-then-assert (declare (salience 1)) =>
   (do-for-all-facts ((?f t)) (< ?f:n 4)
      (printout t ?f:n " ")
      (retract ?f)
      (assert (t (n (+ ?f:n 1)))))
   (printout t crlf))
(defrule assert-then-retract =>
   (do-for-all-facts ((?f t)) (< ?f:n 5)
      (printout t ?f:n " ")
      (assert (t (n (+ ?f:n 1))))
      (retract ?f))
   (printout t crlf))
