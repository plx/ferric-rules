; Every construct type that a module can export and import, defclass included.
(defmodule MAIN (export ?NONE))
(defmodule A
  (export deftemplate ?ALL)
  (export defglobal limit)
  (export deffunction ?NONE)
  (export defgeneric size)
  (export defclass ?ALL))
(deftemplate A::item (slot n))
(defglobal A ?*limit* = 3)
(defgeneric A::size)
(defmethod A::size ((?n INTEGER)) (* 2 ?n))
(deffacts A::seed (item (n 4)))

(defmodule B
  (import A deftemplate item)
  (import A defglobal ?ALL)
  (import A defgeneric size)
  (import A defclass ?ALL))

(defrule B::in-b
  (declare (auto-focus TRUE))
  (item (n ?n))
  =>
  (printout t "in B " ?n " " ?*limit* " " (size ?n) crlf))
