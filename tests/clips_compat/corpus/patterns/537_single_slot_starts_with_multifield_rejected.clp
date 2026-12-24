(deftemplate t (slot s) (multislot m))
(defrule r (t (m $?y)) (t (s $?y&:(eq 1 1))) =>)
