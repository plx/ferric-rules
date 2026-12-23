;; A rejected body removes the previous deffunction, so its later caller is an
;; error too. The previous method survives a rejected one.
;; Level: interaction
;; Covers: deffunction, defmethod, compile-time-validation
(deffunction f (?x) old)
(deffunction f (?x) (missing ?x))
(deffunction caller () (f 1))
(defmethod m ((?x INTEGER)) old)
(defmethod m 1 ((?x INTEGER)) (missing ?x))
(deffunction method-caller () (m 1))
