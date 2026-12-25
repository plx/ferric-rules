; If a fact matches a `not` or `exists` in several ways, the test CE behind it is evaluated
; for one after the other until one decides, although they are all alike to it.
(deftemplate item (slot name) (multislot tags))
(defglobal ?*n* = 0)
(deffunction once-or-from (?first)
  (bind ?*n* (+ ?*n* 1))
  (or (= ?*n* 1) (>= ?*n* ?first)))
(deffunction report ()
  (printout t ?*n* " tests" crlf)
  (bind ?*n* 0))
(defrule none (a) (not (list $? ?x $?)) (test (once-or-from 4)) => (printout t "none" crlf))
(defrule some (b ?k) (exists (row $? ~?k $?)) (test (once-or-from 9)) => (printout t "some " ?k crlf))
(defrule first (not (all $? ? $?)) (test (once-or-from 3)) => (printout t "first" crlf))
(defrule slot (c ?k) (exists (item (tags $? ?k $?))) (test (once-or-from 5)) => (printout t "slot " ?k crlf))
