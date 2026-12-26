;; What follows `A::` is the name of the template, also if it starts with a colon. The name
;; without the colon is free for a relation.
(defmodule A)
(deftemplate A:::t (slot x))
(deffacts A::d (:t (x 1)) (t 2))
(defrule A::r (:t (x ?x)) (t ?y) =>
  (printout t (get-deftemplate-list A) " " ?x " " ?y crlf)
  (facts A))
(defrule MAIN::go => (focus A))
