; The slots that a rule names besides have no part in the constraints on the third
; one, so these run once for all rules, also if one of them is an error.
(deftemplate t (multislot r) (multislot s) (multislot m))
(deffunction tell (?x) (printout t "[" ?x "]" crlf) TRUE)
(defrule each (t (m $? ?x&:(tell ?x)&:(> ?x 1))) => (printout t "each " ?x crlf))
(defrule none (not (t (s $?) (m $? ?x&:(tell ?x)&:(> ?x 1)))) => (printout t "none" crlf))
(defrule some (exists (t (s $?) (r $?) (m $? ?x&:(tell ?x)&:(> ?x 1)))) =>
  (printout t "some" crlf))
