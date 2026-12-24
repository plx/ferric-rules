; A call with a qualified name needs the export of the function, but no import.
(defmodule A (export deffunction f) (export defgeneric ?ALL))
(deffunction A::f () function)
(defmethod A::g () generic)
(defmodule B)
(deffunction B::f () own)
(defrule B::r (declare (auto-focus TRUE)) =>
  (printout t (A::f) " " (A::g) " " (f) " " (B::f) crlf))
