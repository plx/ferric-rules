(defmodule MAIN (export ?ALL))
(deftemplate MAIN::reading (slot value))
(deffacts MAIN::start (reading (value 1)))
(defmodule A (import MAIN deftemplate reading initial-fact) (export ?ALL))
(deftemplate A::known (slot value))
(defrule A::first
  (declare (auto-focus TRUE))
  (reading (value ?v&:(not (any-factp ((?k known)) (= ?k:value ?v)))))
  => (printout t "A" crlf))
(defmodule B (import MAIN deftemplate reading initial-fact))
(deftemplate B::known (slot value))
(defrule B::second
  (declare (auto-focus TRUE))
  (reading (value ?v&:(not (any-factp ((?k known)) (= ?k:value ?v)))))
  => (printout t "B" crlf))
(defmodule C
  (import MAIN deftemplate reading initial-fact)
  (import A deftemplate known))
(defrule C::third
  (declare (auto-focus TRUE))
  (reading (value ?v&:(not (any-factp ((?k known)) (= ?k:value ?v)))))
  => (printout t "C" crlf))
