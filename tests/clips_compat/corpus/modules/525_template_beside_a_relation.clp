; A has a deftemplate `p`, B an ordered relation of that name with facts, whichever is
; first. So has MAIN, which A does not import.
(defmodule B)
(deffacts B::d (p b) (r b))
(defrule B::see (p ?x) => (printout t "B " ?x crlf))
(defmodule A)
(deftemplate A::p (slot x))
(deftemplate A::initial-fact (slot x (default 7)))
(deffacts A::d (p (x a)) (initial-fact))
(defrule A::see (p (x ?x)) (initial-fact (x ?y)) => (printout t "A " ?x " " ?y crlf))
(defrule A::ask => (do-for-all-facts ((?f p)) TRUE (printout t "A asks " ?f:x crlf)))
(defrule B::ask => (do-for-all-facts ((?f p)) TRUE (printout t "B asks " ?f:implied crlf)))
(defrule MAIN::go => (focus A B))
