; MAIN can import what it has exported by then. That changes nothing.
(defmodule MAIN (export ?ALL) (import MAIN ?ALL) (import MAIN deftemplate initial-fact))
(deftemplate item (slot v))
(defglobal ?*limit* = 2)
(deffunction twice (?x) (* 2 ?x))
(deffacts start (item (v 1)) (item (v 3)) (plain 7))
(defrule use
  (item (v ?v&:(> ?v ?*limit*)))
  (plain ?p)
  =>
  (printout t (twice ?v) " " ?p crlf)
  (focus B))
(defmodule B (import MAIN ?ALL))
(defrule B::use
  (item (v ?v))
  (plain ?p)
  =>
  (printout t (twice ?v) " " ?p " " (any-factp ((?f item)) (> ?f:v ?*limit*)) crlf))
