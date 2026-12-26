;; fact-relation gives the plain name of a deftemplate, also if its declaration had a
;; module qualifier. A query can use that name where the deftemplate is visible.
(defmodule A (export deftemplate t u))
(deftemplate A::t (slot x))
(deftemplate u (slot x))
(deffacts A::d (t (x 1)) (u (x 2)))
(defrule A::own ?f <- (t (x ?x)) =>
   (printout t "A: " (fact-relation ?f) " " (fact-relation (+ ?x 1)) crlf)
   (assert (u (x (fact-relation ?f)))))
(defmodule B (import A deftemplate t u))
(deftemplate B::v (slot x))
(deffacts B::d (v (x 3)))
(deffunction B::same (?f)
   (bind ?n 0)
   (do-for-all-facts ((?g (fact-relation ?f))) TRUE (bind ?n (+ ?n 1)))
   ?n)
(defrule B::imported =>
   (do-for-all-facts ((?f t u v)) TRUE
      (printout t "B: " (fact-relation ?f) " " (same ?f) crlf)))
(defrule MAIN::go => (focus A B))
