;; A query that calls `A::big` is the same as one that calls `big` where that
;; name reaches the function of A, and another one where it does not.
;; Level: interaction
;; Covers: defmethod, method redefinition, parameter queries, qualified names
(defmodule MAIN (export ?ALL))
(defmodule A (export deffunction big own))
(deffunction A::big (?x) (> ?x 5))
(deffunction A::own (?x) (> ?x 5))
(defmodule B (import MAIN ?ALL) (import A deffunction big))
(deffunction B::own (?x) (> ?x 5))
(defmethod B::imported ((?x INTEGER (big ?x))) one)
(defmethod B::imported ((?x INTEGER (A::big ?x))) two)
(defmethod B::local ((?x INTEGER (B::own ?x))) one)
(defmethod B::local ((?x INTEGER (own ?x))) two)
(defmethod B::other ((?x INTEGER (own ?x))) one)
(defmethod B::other ((?x INTEGER (A::own ?x))) two)
(defrule B::r (declare (auto-focus TRUE)) =>
  (printout t (imported 7) " " (local 7) " " (other 7) crlf))
