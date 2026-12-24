; No value of s can be the same as a multifield.
(deftemplate t (slot s) (multislot m))
(defrule r (t (m $?y)) (t (s :(eq 1 1)&$?y)) =>)
