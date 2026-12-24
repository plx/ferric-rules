; A call runs a visible generic function before a visible deffunction, but funcall
; and sort look for the deffunction first. None runs one that it does not see.
(defmodule HIDDEN)
(deffunction HIDDEN::h () hidden)
(defmodule A (export ?ALL))
(defmodule B (import A ?ALL))
(defmethod B::f () generic)
(deffunction A::f () function)
(defmethod B::before (?a ?b) (> ?b ?a))
(deffunction A::before (?a ?b) (> ?a ?b))
(defmethod B::h () visible)
(defmodule C (import A ?ALL))
(defrule B::r (declare (auto-focus TRUE)) =>
  (printout t (f) " " (funcall f) " " (h) " " (sort before 2 1 3) crlf)
  (focus C))
(defrule C::r => (printout t (f) crlf))
