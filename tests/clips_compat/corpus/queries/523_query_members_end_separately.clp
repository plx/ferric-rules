; Each member of a query, and each template of a member, ends on its own.
(deftemplate a (slot n))
(deftemplate b (slot n))
(deffacts d (a (n 1)) (a (n 2)) (b (n 1)) (b (n 2)))
(defglobal ?*left* = 3)
(deffunction pairs ()
   (do-for-all-facts ((?x a) (?y b)) TRUE
      (printout t ?x:n "-" ?y:n " ")
      (if (> ?*left* 0) then
         (bind ?*left* (- ?*left* 1))
         (retract ?y)
         (assert (b (n (+ ?y:n 10)))))))
(defrule members (declare (salience 2)) => (pairs) (printout t crlf))
(defrule templates (declare (salience 1)) =>
   (do-for-all-facts ((?x a b)) (< ?x:n 100)
      (printout t ?x:n " ")
      (retract ?x)
      (assert (a (n (+ ?x:n 100)))))
   (printout t crlf))
(defrule rest => (do-for-all-facts ((?x a b)) TRUE (printout t ?x:n " ")) (printout t crlf))
