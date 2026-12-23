;; Seeds may read a defglobal that the source defines after them.
;; Level: boundary
;; Covers: deffacts, assertion-expression, defglobal, source-order
(deffacts d (p ?*late*) (q (+ ?*late* 1)))
(defglobal ?*late* = 3)
(defrule show-p (declare (salience 1)) (p ?x) => (printout t "p " ?x crlf))
(defrule show-q (q ?x) => (printout t "q " ?x crlf))
