; A name in a query belongs to the module that contains the query, a computed one to
; the current module.
(defmodule A (export deffunction ?ALL))
(deffacts A::d (p a1) (p a2))
(deffunction A::named () (do-for-all-facts ((?f p)) TRUE (printout t ?f:implied)) (printout t crlf))
(deffunction A::computed (?n) (do-for-all-facts ((?f ?n)) TRUE (printout t ?f:implied)) (printout t crlf))
(defmodule B (import A deffunction ?ALL))
(deffacts B::d (p b))
(defrule B::ask
  =>
  (named)
  (computed p)
  (do-for-all-facts ((?f p)) TRUE (printout t ?f:implied))
  (printout t crlf)
  (focus A)
  (do-for-all-facts ((?f p)) TRUE (printout t ?f:implied))
  (do-for-all-facts ((?f (sym-cat p))) TRUE (printout t ?f:implied))
  (printout t crlf))
(defrule MAIN::go => (focus B))
