;; Callables defined with a qualified name are called by their local name, also
;; from their own bodies, or with a qualifier.
;; Level: interaction
;; Covers: modules, defmodule, deffunction, defgeneric, defmethod, qualified-names, qualified-function-call
(defmodule LIB (export ?ALL))
(deffunction LIB::twice (?x) (* 2 ?x))
(deffunction LIB::fact (?n) (if (<= ?n 1) then 1 else (* ?n (fact (- ?n 1)))))
(defgeneric LIB::kind)
(defmethod LIB::kind ((?x INTEGER)) integer)
(defmethod kind ((?x SYMBOL)) symbol)
(defmethod LIB::auto ((?x NUMBER)) (twice ?x))
(defmodule USER (import LIB ?ALL))
(deffunction USER::local () (twice 21))
(defrule USER::r (declare (auto-focus TRUE))
  =>
  (printout t (twice 2) " " (LIB::twice 3) " " (fact 5) crlf)
  (printout t (kind 1) " " (kind a) " " (LIB::kind b) crlf)
  (printout t (auto 4) " " (LIB::auto 5) " " (local) crlf))
